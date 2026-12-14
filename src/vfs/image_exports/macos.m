// Runs in a disposable helper with no file paths. ImageIO decodes only one
// still image, then we draw fresh sRGB pixels to apply EXIF orientation and
// avoid carrying arbitrary source dictionaries into the new file.
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ImageIO/ImageIO.h>

typedef struct {
    uint32_t width, height, outputWidth, outputHeight;
    uint32_t orientation, transparency;
    uint8_t *bytes;
    size_t length;
} PawEncodedImage;

static BOOL allowed(CGImageSourceRef source) {
    NSString *type = (__bridge NSString *)CGImageSourceGetType(source);
    if (!type) return NO;
    return [@[@"public.png", @"public.jpeg", @"public.tiff", @"public.heic", @"public.heif",
              @"com.compuserve.gif", @"org.webmproject.webp", @"com.microsoft.bmp"] containsObject:type];
}

static int render(CGImageSourceRef source, unsigned edge, unsigned format,
                  unsigned quality, PawEncodedImage *out) {
    if (!source || !allowed(source) || CGImageSourceGetStatus(source) != kCGImageStatusComplete)
        return 1;
    if (CGImageSourceGetCount(source) != 1) return 2;
    NSDictionary *properties = CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source, 0, NULL));
    NSUInteger width = [properties[(__bridge NSString *)kCGImagePropertyPixelWidth] unsignedIntegerValue];
    NSUInteger height = [properties[(__bridge NSString *)kCGImagePropertyPixelHeight] unsignedIntegerValue];
    NSUInteger orientation = [properties[(__bridge NSString *)kCGImagePropertyOrientation] unsignedIntegerValue];
    if (!width || !height || width > 8192 || height > 8192 || width * height > 16 * 1024 * 1024)
        return 3;
    if (!orientation) orientation = 1;
    if (orientation > 8) return 1;
    out->orientation = (uint32_t)orientation;
    out->width = (uint32_t)width;
    out->height = (uint32_t)height;
    NSUInteger longest = MAX(width,height);
    if (edge) longest = MIN(edge,longest);
    NSDictionary *options = @{
        (__bridge NSString *)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
        (__bridge NSString *)kCGImageSourceCreateThumbnailWithTransform: @YES,
        (__bridge NSString *)kCGImageSourceThumbnailMaxPixelSize: @(longest),
        (__bridge NSString *)kCGImageSourceShouldCacheImmediately: @YES,
    };
    CGImageRef decoded = CGImageSourceCreateThumbnailAtIndex(source, 0, (__bridge CFDictionaryRef)options);
    if (!decoded) return 1;
    CGColorSpaceRef space = NULL;
    CGContextRef context = NULL;
    CGImageRef image = NULL;
    CGImageDestinationRef destination = NULL;
    CGImageSourceRef verify = NULL;
    int status = 4;
    @try {
        size_t w = CGImageGetWidth(decoded), h = CGImageGetHeight(decoded);
        if (!w || !h || MAX(w,h) != longest || w*h > 16*1024*1024 ||
            CGImageSourceGetStatusAtIndex(source,0) != kCGImageStatusComplete) return 1;
        size_t orientedW = orientation >= 5 ? height : width;
        size_t orientedH = orientation >= 5 ? width : height;
        if (fabs((double)orientedW*longest/MAX(width,height)-w) > 1 ||
            fabs((double)orientedH*longest/MAX(width,height)-h) > 1) return 1;
        out->outputWidth = (uint32_t)w;
        out->outputHeight = (uint32_t)h;
        space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if (!space) return 4;
        context = CGBitmapContextCreate(NULL,w,h,8,w*4,space,
                            kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        if (!context) return 4;
        CGContextSetBlendMode(context,kCGBlendModeCopy);
        CGContextDrawImage(context,CGRectMake(0,0,w,h),decoded);
        uint8_t *pixels = CGBitmapContextGetData(context);
        if (!pixels) return 4;
        for (size_t i=0; i<w*h; i++) {
            uint8_t *p = pixels+i*4;
            if (p[3] == 255) continue;
            out->transparency = 1;
            if (format != 2) break;
            // Composite premultiplied components over opaque white for JPEG.
            for (size_t channel=0; channel<3; channel++)
                p[channel] = (uint8_t)MIN(255,(int)p[channel]+255-p[3]);
            p[3] = 255;
        }
        image = CGBitmapContextCreateImage(context);
        if (!image) return 4;
        NSMutableData *data = [NSMutableData data];
        CFStringRef type = format == 1 ? CFSTR("public.png") :
                            format == 2 ? CFSTR("public.jpeg") : CFSTR("public.tiff");
        destination = CGImageDestinationCreateWithData((__bridge CFMutableDataRef)data,type,1,NULL);
        if (!destination) return 4;
        NSDictionary *settings = format == 2 ? @{
            (__bridge NSString *)kCGImageDestinationLossyCompressionQuality: @(quality/100.0)
        } : @{};
        CGImageDestinationAddImage(destination,image,(__bridge CFDictionaryRef)settings);
        if (!CGImageDestinationFinalize(destination) || !data.length) return 4;
        if (data.length > 64*1024*1024) return 5;
        verify = CGImageSourceCreateWithData((__bridge CFDataRef)data,NULL);
        if (!verify || CGImageSourceGetCount(verify) != 1 ||
            CGImageSourceGetStatus(verify) != kCGImageStatusComplete ||
            !CGImageSourceGetType(verify) || !CFEqual(CGImageSourceGetType(verify),type)) return 4;
        NSDictionary *result = CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(verify,0,NULL));
        if ([result[(__bridge NSString *)kCGImagePropertyPixelWidth] unsignedIntegerValue] != w ||
            [result[(__bridge NSString *)kCGImagePropertyPixelHeight] unsignedIntegerValue] != h ||
            [result[(__bridge NSString *)kCGImagePropertyOrientation] unsignedIntegerValue] > 1) return 4;
        uint8_t *copy = malloc(data.length);
        if (!copy) return 4;
        memcpy(copy,data.bytes,data.length);
        out->bytes = copy;
        out->length = data.length;
        status = 0;
    } @finally {
        if (verify) CFRelease(verify);
        if (destination) CFRelease(destination);
        if (image) CGImageRelease(image);
        if (context) CGContextRelease(context);
        if (space) CGColorSpaceRelease(space);
        CGImageRelease(decoded);
    }
    return status;
}

int paw_encode_image(const uint8_t *bytes, size_t length, uint32_t edge,
                     uint32_t format, uint32_t quality, PawEncodedImage *out) {
    if (!out || !bytes || !length || length > 32*1024*1024 || format < 1 || format > 3 ||
        quality < 1 || quality > 100 || edge > 8192) return 1;
    @autoreleasepool {
        CGImageSourceRef source = NULL;
        @try {
            NSData *data = [NSData dataWithBytesNoCopy:(void *)bytes length:length freeWhenDone:NO];
            source = CGImageSourceCreateWithData((__bridge CFDataRef)data,NULL);
            return render(source,edge,format,quality,out);
        } @catch (NSException *exception) {
            (void)exception;
            return 4;
        } @finally {
            if (source) CFRelease(source);
        }
    }
}

// Return only a summary of the original metadata groups. The output verifier
// also asks ImageIO to decode the new PNG and inspects its metadata again.
int paw_image_metadata_groups(const uint8_t *bytes, size_t length, int verify) {
    if (!bytes || !length || length > 64*1024*1024) return -1;
    @autoreleasepool {
        CGImageSourceRef source = NULL;
        CGImageMetadataRef metadata = NULL;
        CGImageRef image = NULL;
        @try {
            NSData *data = [NSData dataWithBytesNoCopy:(void *)bytes length:length freeWhenDone:NO];
            source = CGImageSourceCreateWithData((__bridge CFDataRef)data,NULL);
            if (!source || CGImageSourceGetCount(source) != 1 ||
                CGImageSourceGetStatus(source) != kCGImageStatusComplete) return -1;
            if (verify) {
                if (!CGImageSourceGetType(source) ||
                    !CFEqual(CGImageSourceGetType(source), CFSTR("public.png"))) return -1;
                NSDictionary *options = @{(__bridge NSString *)kCGImageSourceShouldCacheImmediately:@YES};
                image = CGImageSourceCreateImageAtIndex(source,0,(__bridge CFDictionaryRef)options);
                if (!image || CGImageSourceGetStatusAtIndex(source,0)!=kCGImageStatusComplete) return -1;
            }
            NSDictionary *fields = CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source,0,NULL));
            if (!fields) return -1;
            int bits = 0;
            if (fields[(__bridge NSString *)kCGImagePropertyGPSDictionary]) bits |= 1;
            if (fields[(__bridge NSString *)kCGImagePropertyExifDictionary] ||
                fields[(__bridge NSString *)kCGImagePropertyTIFFDictionary] ||
                fields[(__bridge NSString *)kCGImagePropertyExifAuxDictionary]) bits |= 2;
            if (fields[(__bridge NSString *)kCGImagePropertyIPTCDictionary]) bits |= 4;
            NSDictionary *png = fields[(__bridge NSString *)kCGImagePropertyPNGDictionary];
            if (png[(__bridge NSString *)kCGImagePropertyPNGAuthor] ||
                png[(__bridge NSString *)kCGImagePropertyPNGComment] ||
                png[(__bridge NSString *)kCGImagePropertyPNGDescription] ||
                png[(__bridge NSString *)kCGImagePropertyPNGTitle] ||
                png[(__bridge NSString *)kCGImagePropertyPNGCopyright]) bits |= 8;
            metadata = CGImageSourceCopyMetadataAtIndex(source,0,NULL);
            if (metadata) {
                NSArray *tags = CFBridgingRelease(CGImageMetadataCopyTags(metadata));
                if (tags.count) bits |= 8;
            }
            return bits;
        } @catch (NSException *exception) {
            (void)exception;
            return -1;
        } @finally {
            if (image) CGImageRelease(image);
            if (metadata) CFRelease(metadata);
            if (source) CFRelease(source);
        }
    }
}
