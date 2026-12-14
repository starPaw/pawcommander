#import <AppKit/AppKit.h>

// AppKit can run a nested event loop while a menu is open. Leave its current
// rows and weak action targets intact until the user finishes tracking it.
@interface PawStatusOwner : NSObject <NSMenuDelegate>
@property(nonatomic,strong) NSStatusItem *item;
@property(nonatomic) BOOL tracking;
@end
@implementation PawStatusOwner
- (void)menuWillOpen:(NSMenu *)menu { (void)menu; self.tracking = YES; }
- (void)menuDidClose:(NSMenu *)menu { (void)menu; self.tracking = NO; }
@end

// An opaque, +1 retained item crosses the FFI boundary. Rust's main-thread
// owner pairs installation with a single detach, including on app shutdown.
void *paw_menu_bar_install(void) {
    if (!NSThread.isMainThread || !NSApp) return NULL;
    NSStatusBar *bar = NSStatusBar.systemStatusBar;
    NSStatusItem *item = [bar statusItemWithLength:NSVariableStatusItemLength];
    if (!item) return NULL;
    NSStatusBarButton *button = item.button;
    if (!button) {
        [bar removeStatusItem:item];
        return NULL;
    }
    NSImage *icon = nil;
    if (@available(macOS 11.0, *)) {
        icon = [NSImage imageWithSystemSymbolName:@"pawprint.fill"
                          accessibilityDescription:@"PawCommander"];
    }
    if (icon) {
        icon.template = YES;
        button.image = icon;
        button.imagePosition = NSImageLeading;
    }
    button.title = icon ? @"" : @"PC";
    button.toolTip = @"PawCommander";
    button.accessibilityLabel = @"PawCommander";
    PawStatusOwner *owner = [PawStatusOwner new];
    owner.item = item;
    return (__bridge_retained void *)owner;
}

bool paw_menu_bar_tracking(void *token) {
    PawStatusOwner *owner = (__bridge PawStatusOwner *)token;
    return owner.tracking;
}

bool paw_menu_bar_update(void *token, NSMenu *menu, size_t count) {
    PawStatusOwner *owner = (__bridge PawStatusOwner *)token;
    if (owner.tracking) return false;
    NSStatusItem *item = owner.item;
    NSStatusBarButton *button = item.button;
    NSString *prefix = button.image ? @"" : @"PC";
    NSString *amount = count > 99 ? @"99+" : [NSString stringWithFormat:@"%zu", count];
    button.title = count ? [prefix stringByAppendingFormat:@" %@", amount] : prefix;
    menu.delegate = owner;
    item.menu = menu;
    return true;
}

void paw_menu_bar_remove(void *token) {
    PawStatusOwner *owner = (__bridge_transfer PawStatusOwner *)token;
    NSStatusItem *item = owner.item;
    item.menu.delegate = nil;
    item.menu = nil;
    [NSStatusBar.systemStatusBar removeStatusItem:item];
}

// Only called for an explicit handoff. Never bypass an app-modal sheet or
// alter activation policy, close behavior or the user's login items.
void paw_menu_bar_activate(void) {
    if (NSApp.hidden) [NSApp unhide:nil];
    if (@available(macOS 14.0, *)) {
        [NSApp activate];
    } else {
        [NSApp activateIgnoringOtherApps:YES];
    }
}
