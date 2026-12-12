// The picker and all delegate callbacks live on AppKit's main thread. The UI
// never calls back into Rust from a nested menu tracking loop.
#import <AppKit/AppKit.h>

typedef NS_ENUM(int, PawShareState) {
    PawSharePending = 0, PawShareCancelled = 1, PawShareCompleted = 2,
    PawShareUnavailable = 3, PawShareFailed = 4,
};

@interface PawShareSession : NSObject <NSSharingServicePickerDelegate, NSSharingServiceDelegate>
@property(nonatomic,weak) NSView *view;
@property(nonatomic,copy) NSArray<NSURL *> *urls;
@property(nonatomic,strong) NSMenu *menu;
@property(nonatomic,strong) NSSharingServicePicker *picker;
@property(nonatomic,strong) NSSharingService *service;
@property(nonatomic) PawShareState state;
@property(nonatomic) BOOL noServices;
- (void)present:(NSString *)summary unavailable:(NSString *)unavailable cancel:(NSString *)cancel;
- (void)detach;
@end

@implementation PawShareSession
- (void)finish:(PawShareState)result {
    if (self.state == PawSharePending) self.state = result;
}

- (void)cancelSelection:(NSMenuItem *)sender {
    [self finish:PawShareCancelled];
}

- (void)performService:(NSMenuItem *)sender {
    // Only the chosen native menu item may reach this method. Do not select
    // recipients, synthesize events, retry a failed service or choose a fallback.
    if (self.state != PawSharePending || self.service || sender.target != self ||
        sender.menu != self.menu || !sender.enabled) return;
    @try {
        NSSharingService *chosen = sender.representedObject;
        if (![chosen isKindOfClass:NSSharingService.class] || ![chosen canPerformWithItems:self.urls]) {
            [self finish:PawShareUnavailable];
            return;
        }
        self.service = chosen;
        chosen.delegate = self;
        [chosen performWithItems:self.urls];
    } @catch (NSException *exception) {
        [self finish:PawShareFailed];
    }
}

- (void)addService:(NSSharingService *)service title:(NSString *)title {
    NSMenuItem *item = [self.menu addItemWithTitle:title action:@selector(performService:) keyEquivalent:@""];
    item.target = self;
    item.representedObject = service;
    item.enabled = (service != nil);
    item.image = service.image;
}

- (void)present:(NSString *)summary unavailable:(NSString *)unavailable cancel:(NSString *)cancel {
    if (self.state != PawSharePending) return;
    NSView *view = self.view;
    if (!view.window.isKeyWindow || !view.window.isVisible) {
        [self finish:PawShareCancelled];
        return;
    }
    NSMenu *menu = [[NSMenu alloc] initWithTitle:summary];
    menu.autoenablesItems = NO;
    self.menu = menu;
    [menu addItemWithTitle:summary action:nil keyEquivalent:@""].enabled = NO;
    [menu addItem:NSMenuItem.separatorItem];
    NSSharingService *airdrop = [NSSharingService sharingServiceNamed:NSSharingServiceNameSendViaAirDrop];
    if (![airdrop canPerformWithItems:self.urls]) airdrop = nil;
    // The picker showRelativeToRect: API requires mouseDown. The standard
    // share item is also valid for keyboard and accessibility invocations.
    if (@available(macOS 13.0, *)) {
        self.picker = [[NSSharingServicePicker alloc] initWithItems:self.urls];
        self.picker.delegate = self;
        NSMenuItem *standard = self.picker.standardShareMenuItem;
        if (standard) [menu addItem:standard];
    } else {
        // Older systems expose their native services individually.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        NSArray<NSSharingService *> *services = [NSSharingService sharingServicesForItems:self.urls];
#pragma clang diagnostic pop
        for (NSSharingService *service in services) {
            if (![service.title isEqualToString:airdrop.title] && [service canPerformWithItems:self.urls])
                [self addService:service title:service.menuItemTitle ?: service.title];
        }
    }
    if (menu.numberOfItems == 2 && !airdrop) {
        [self finish:PawShareUnavailable];
        return;
    }
    [self addService:airdrop title:airdrop ? @"AirDrop…" : unavailable];
    [menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *dismiss = [menu addItemWithTitle:cancel action:@selector(cancelSelection:) keyEquivalent:@""];
    dismiss.target = self;
    NSRect rect = view.visibleRect;
    NSPoint location = NSMakePoint(NSMidX(rect) - menu.size.width / 2.0, NSMidY(rect));
    BOOL selected = [menu popUpMenuPositioningItem:nil atLocation:location inView:view];
    if (!selected && !self.service) [self finish:PawShareCancelled];
}

- (NSArray<NSSharingService *> *)sharingServicePicker:(NSSharingServicePicker *)picker
                         sharingServicesForItems:(NSArray *)items
                         proposedSharingServices:(NSArray<NSSharingService *> *)services {
    self.noServices = services.count == 0;
    return services;
}

- (id<NSSharingServiceDelegate>)sharingServicePicker:(NSSharingServicePicker *)picker
                         delegateForSharingService:(NSSharingService *)service {
    return self;
}

- (void)sharingServicePicker:(NSSharingServicePicker *)picker
    didChooseSharingService:(NSSharingService *)service {
    if (!service) {
        [self finish:self.noServices ? PawShareUnavailable : PawShareCancelled];
        return;
    }
    self.service = service;
    // The system picker performs the selected service itself.
}

- (NSWindow *)sharingService:(NSSharingService *)service sourceWindowForShareItems:(NSArray *)items
                         sharingContentScope:(NSSharingContentScope *)scope {
    return self.view.window;
}

- (void)sharingService:(NSSharingService *)service didFailToShareItems:(NSArray *)items error:(NSError *)error {
    BOOL cancelled = ([error.domain isEqual:NSCocoaErrorDomain] && error.code == NSUserCancelledError)
        || ([error.domain isEqual:NSURLErrorDomain] && error.code == NSURLErrorCancelled);
    [self finish:cancelled ? PawShareCancelled : PawShareFailed];
}

- (void)sharingService:(NSSharingService *)service didShareItems:(NSArray *)items {
    [self finish:PawShareCompleted];
}

- (void)detach {
    [self finish:PawShareCancelled];
    [self.menu cancelTracking];
    self.menu = nil;
    self.picker.delegate = nil;
    if (@available(macOS 13.0, *)) {
        if (!self.service) [self.picker close];
    }
    if (self.service.delegate == self) self.service.delegate = nil;
    self.service = nil;
    self.picker = nil;
}
@end

// Rust owns the returned +1 reference, including while a service is active.
void *paw_share_begin(NSView *view, NSArray<NSURL *> *urls, NSString *summary,
                      NSString *unavailable, NSString *cancel) {
    @autoreleasepool {
        @try {
            if (!NSThread.isMainThread || !view.window || !urls.count) return NULL;
            for (NSURL *url in urls) if (!url.isFileURL) return NULL;
            PawShareSession *session = [PawShareSession new];
            session.view = view;
            session.urls = urls;
            // Exit the eframe update before starting AppKit's menu event loop.
            dispatch_async(dispatch_get_main_queue(), ^{
                @try { [session present:summary unavailable:unavailable cancel:cancel]; }
                @catch (NSException *exception) { [session finish:PawShareFailed]; }
            });
            return (__bridge_retained void *)session;
        } @catch (NSException *exception) {
            return NULL;
        }
    }
}
int paw_share_status(PawShareSession *session) {
    return session.state;
}
void paw_share_release_ui(PawShareSession *session) {
    @try { [session detach]; }
    @catch (NSException *exception) { /* No AppKit exception may unwind into Rust. */ }
}
