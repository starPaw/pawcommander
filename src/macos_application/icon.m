#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>

bool paw_app_icon(NSURL *url, uint8_t *pixels, size_t edge) {
    @autoreleasepool {
        NSString *path = url.path;
        if (path == nil) {
            return false;
        }
        CGColorSpaceRef colors = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (colors == NULL) {
            return false;
        }
        CGContextRef bitmap = CGBitmapContextCreate(pixels, edge, edge, 8, edge * 4, colors,
                                                   kCGBitmapByteOrder32Big | kCGImageAlphaPremultipliedLast);
        CGColorSpaceRelease(colors);
        if (bitmap == NULL) {
            return false;
        }
        @try {
            NSImage *icon = [NSWorkspace.sharedWorkspace iconForFile:path];
            NSGraphicsContext *graphics = [NSGraphicsContext graphicsContextWithCGContext:bitmap flipped:NO];
            [NSGraphicsContext saveGraphicsState];
            @try {
                NSGraphicsContext.currentContext = graphics;
                [icon drawInRect:NSMakeRect(0, 0, edge, edge)
                        fromRect:NSZeroRect
                       operation:NSCompositingOperationSourceOver
                        fraction:1.0];
                return icon != nil;
            } @finally {
                [NSGraphicsContext restoreGraphicsState];
            }
        } @catch (NSException *exception) {
            return false;
        } @finally {
            CGContextRelease(bitmap);
        }
    }
}
