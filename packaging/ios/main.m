// The app's native entry point. The Rust core owns the run loop (winit calls UIApplicationMain),
// so this only picks the data folder and hands over to Rust.

#import <Foundation/Foundation.h>

// Defined in Rust (src/ios.rs).
int32_t xtream_ios_main(const char *data_dir);
void xtream_record_crash(const char *text);

static void XtreamUncaughtException(NSException *exception) {
    NSString *report = [NSString stringWithFormat:@"NSException: %@ — %@\n%@",
                        exception.name ?: @"unknown",
                        exception.reason ?: @"(no reason)",
                        [exception.callStackSymbols componentsJoinedByString:@"\n"]];
    xtream_record_crash(report.UTF8String);
}

int main(int argc, char *argv[]) {
    (void)argc;
    (void)argv;
    @autoreleasepool {
        NSSetUncaughtExceptionHandler(&XtreamUncaughtException);
        // Same place as the desktop data folder, inside the app's sandbox. It is backed up by iCloud
        // unless excluded, which is fine for the database and the image cache.
        NSURL *support = [[[NSFileManager defaultManager] URLsForDirectory:NSApplicationSupportDirectory
                                                                  inDomains:NSUserDomainMask] firstObject];
        NSString *dir = [support.path stringByAppendingPathComponent:@"xtream"];
        [[NSFileManager defaultManager] createDirectoryAtPath:dir
                                  withIntermediateDirectories:YES
                                                   attributes:nil
                                                        error:nil];
        return xtream_ios_main(dir.fileSystemRepresentation);
    }
}
