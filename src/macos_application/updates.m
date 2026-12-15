#import <AppKit/AppKit.h>

#if PAW_HAS_SPARKLE
#import <Sparkle/Sparkle.h>

@interface PawUpdateDelegate : NSObject <SPUUpdaterDelegate>
@property(nonatomic, copy) void (^install)(void);
@property(nonatomic) BOOL installing;
@end

@implementation PawUpdateDelegate
- (BOOL)updater:(SPUUpdater *)updater
    shouldPostponeRelaunchForUpdate:(SUAppcastItem *)item
                 untilInvokingBlock:(void (^)(void))install {
    self.install = install;
    return YES;
}

- (void)updater:(SPUUpdater *)updater
    didFinishUpdateCycleForUpdateCheck:(SPUUpdateCheck)check error:(NSError *)error {
    self.install = nil;
    self.installing = NO;
}
@end

static PawUpdateDelegate *delegate;
static SPUStandardUpdaterController *controller;
#endif

bool paw_updates_start(void) {
#if PAW_HAS_SPARKLE
    if (controller) return true;
    NSBundle *host = NSBundle.mainBundle;
    if (![host objectForInfoDictionaryKey:@"SUFeedURL"] ||
        ![host objectForInfoDictionaryKey:@"SUPublicEDKey"]) return false;

    NSURL *url = [host.privateFrameworksURL URLByAppendingPathComponent:@"Sparkle.framework"];
    if (![[NSBundle bundleWithURL:url] loadAndReturnError:NULL]) return false;
    Class type = NSClassFromString(@"SPUStandardUpdaterController");
    if (!type) return false;
    delegate = [PawUpdateDelegate new];
    controller = [[type alloc] initWithStartingUpdater:YES updaterDelegate:delegate
                                    userDriverDelegate:nil];
    return controller != nil;
#else
    return false;
#endif
}

void paw_updates_check(void) {
#if PAW_HAS_SPARKLE
    [controller checkForUpdates:nil];
#endif
}

bool paw_updates_pending(void) {
#if PAW_HAS_SPARKLE
    return delegate.install != nil;
#else
    return false;
#endif
}

bool paw_updates_installing(void) {
#if PAW_HAS_SPARKLE
    return delegate.installing;
#else
    return false;
#endif
}

void paw_updates_install(void) {
#if PAW_HAS_SPARKLE
    void (^install)(void) = delegate.install;
    if (!install) return;
    delegate.installing = YES;
    delegate.install = nil;
    install();
#endif
}
