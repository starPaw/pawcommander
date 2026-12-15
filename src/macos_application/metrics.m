#import <Foundation/Foundation.h>

static NSString *const enabledKey = @"PawMetricsEnabled";
static NSString *const identifierKey = @"PawMetricsInstallation";
static NSString *const lastAttemptKey = @"PawMetricsLastAttempt";
static NSURLSessionDataTask *attempt;

static NSURL *metricsEndpoint(void) {
    id raw = [NSBundle.mainBundle objectForInfoDictionaryKey:@"PawMetricsURL"];
    if (![raw isKindOfClass:NSString.class]) return nil;
    NSURL *url = [NSURL URLWithString:raw];
    return [url.scheme isEqualToString:@"https"] && url.host.length &&
        !url.user && !url.password && !url.query && !url.fragment ? url : nil;
}

bool paw_metrics_available(void) {
    return metricsEndpoint() != nil;
}

bool paw_metrics_enabled(void) {
    return [NSUserDefaults.standardUserDefaults boolForKey:enabledKey];
}

void paw_metrics_set_enabled(bool enabled) {
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    [defaults setBool:enabled forKey:enabledKey];
    if (!enabled) {
        [attempt cancel];
        attempt = nil;
        [defaults removeObjectForKey:identifierKey];
        [defaults removeObjectForKey:lastAttemptKey];
    }
}

void paw_metrics_record_use(void) {
    NSURL *url = metricsEndpoint();
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    if (!url || ![defaults boolForKey:enabledKey]) return;

    NSDate *now = NSDate.date;
    NSDate *last = [defaults objectForKey:lastAttemptKey];
    if ([last isKindOfClass:NSDate.class] && [now timeIntervalSinceDate:last] < 86400) return;

    NSString *identifier = [defaults stringForKey:identifierKey];
    if (!identifier) {
        identifier = NSUUID.UUID.UUIDString.lowercaseString;
        [defaults setObject:identifier forKey:identifierKey];
    }
    NSString *version = [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
    if (!version.length) return;
    NSData *body = [NSJSONSerialization dataWithJSONObject:@{
        @"installation": identifier, @"version": version
    } options:0 error:NULL];
    if (!body) return;

    NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
    request.HTTPMethod = @"POST";
    request.HTTPBody = body;
    request.timeoutInterval = 10;
    [request setValue:@"application/json" forHTTPHeaderField:@"Content-Type"];
    [request setValue:@"PawCommander" forHTTPHeaderField:@"User-Agent"];
    NSURLSessionConfiguration *configuration = NSURLSessionConfiguration.ephemeralSessionConfiguration;
    configuration.HTTPShouldSetCookies = NO;
    configuration.URLCredentialStorage = nil;
    NSURLSession *session = [NSURLSession sessionWithConfiguration:configuration];
    [defaults setObject:now forKey:lastAttemptKey];
    attempt = [session dataTaskWithRequest:request];
    [attempt resume];
    [session finishTasksAndInvalidate];
}
