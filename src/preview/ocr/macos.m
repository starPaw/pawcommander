// This bridge is linked into the isolated helper process. Its input is a
// bounded byte snapshot, never a document URL, path or saved credential.
#import <ImageIO/ImageIO.h>
#import <PDFKit/PDFKit.h>
#import <Vision/Vision.h>
#include "../pdf_annotations.h"

enum { PawInvalid = 1, PawProtected, PawLanguage, PawRender, PawRecognition, PawTooLarge, PawRedaction };
enum { PawEnglish = 1, PawRussian = 2 };
enum { PawEmbedded = 1, PawClipped = 2 };
static const size_t MaxEdge = 2800;

@interface PawPageSource : NSObject
@property(nonatomic,strong) PDFDocument *pdf;
@property(nonatomic,strong) NSData *image;
@property(nonatomic,copy) NSArray<NSString *> *languages;
@end
@implementation PawPageSource
@end

static NSArray<NSString *> *recognitionLanguages(unsigned *mask) {
    VNRecognizeTextRequest *request = [VNRecognizeTextRequest new];
    request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
    NSArray<NSString *> *supported;
    if (@available(macOS 12.0, *)) {
        supported = [request supportedRecognitionLanguagesAndReturnError:nil];
    } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        supported = [VNRecognizeTextRequest supportedRecognitionLanguagesForTextRecognitionLevel:
                     request.recognitionLevel revision:request.revision error:nil];
#pragma clang diagnostic pop
    }
    NSMutableArray *languages = [NSMutableArray array];
    if ([supported containsObject:@"ru-RU"]) {
        [languages addObject:@"ru-RU"];
        *mask |= PawRussian;
    }
    if ([supported containsObject:@"en-US"]) {
        [languages addObject:@"en-US"];
        *mask |= PawEnglish;
    }
    return languages;
}

void *paw_ocr_open(const uint8_t *bytes, size_t length, int pdf, size_t *pages,
                   unsigned *languages, int *error) {
    @autoreleasepool {
        @try {
            *pages = 0;
            *languages = 0;
            *error = PawInvalid;
            if (!bytes || !length || length > 64 * 1024 * 1024) return NULL;
            PawPageSource *document = [PawPageSource new];
            NSData *data = [NSData dataWithBytes:bytes length:length];
            if (pdf) {
                PDFDocument *source = [[PDFDocument alloc] initWithData:data];
                if (!source) return NULL;
                if (source.isLocked || !source.allowsCopying) {
                    *error = PawProtected;
                    return NULL;
                }
                if (!source.pageCount) return NULL;
                if (source.pageCount > 10000) {
                    *error = PawTooLarge;
                    return NULL;
                }
                document.pdf = source;
                *pages = source.pageCount;
            } else {
                document.image = data;
                *pages = 1;
            }
            document.languages = recognitionLanguages(languages);
            *error = 0;
            return (__bridge_retained void *)document;
        } @catch (NSException *exception) {
            *error = PawInvalid;
            return NULL;
        }
    }
}

void paw_ocr_close(void *handle) {
    @autoreleasepool {
        if (handle) CFRelease(handle);
    }
}

static CGImageRef photo(NSData *bytes) CF_RETURNS_RETAINED {
    CGImageSourceRef source = CGImageSourceCreateWithData((__bridge CFDataRef)bytes,NULL);
    if (!source) return NULL;
    @try {
        if (!CGImageSourceGetCount(source)) return NULL;
        NSDictionary *props = CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source,0,NULL));
        double w = [props[(__bridge id)kCGImagePropertyPixelWidth] doubleValue];
        double h = [props[(__bridge id)kCGImagePropertyPixelHeight] doubleValue];
        if (!isfinite(w) || !isfinite(h) || w < 1 || h < 1 || w*h > 80000000) return NULL;
        NSDictionary *options = @{
            (__bridge id)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
            (__bridge id)kCGImageSourceCreateThumbnailWithTransform: @YES,
            (__bridge id)kCGImageSourceThumbnailMaxPixelSize: @(MaxEdge),
        };
        return CGImageSourceCreateThumbnailAtIndex(source,0,(__bridge CFDictionaryRef)options);
    } @finally {
        CFRelease(source);
    }
}

static CGImageRef raster(PDFPage *page) CF_RETURNS_RETAINED {
    CGPDFPageRef ref = page.pageRef;
    if (!ref) return NULL;
    CGRect box = CGPDFPageGetBoxRect(ref,kCGPDFCropBox);
    CGSize points = box.size;
    if (CGPDFPageGetRotationAngle(ref)%180 != 0) points = CGSizeMake(points.height,points.width);
    if (CGRectIsNull(box) || CGRectIsInfinite(box) || CGRectIsEmpty(box) ||
        !isfinite(points.width) || !isfinite(points.height) ||
        points.width < 1 || points.height < 1 || fmax(points.width,points.height)>100000) return NULL;
    CGFloat scale = MaxEdge/fmax(points.width,points.height);
    size_t width = (size_t)ceil(points.width*scale);
    size_t height = (size_t)ceil(points.height*scale);
    CGColorSpaceRef colors = CGColorSpaceCreateDeviceRGB();
    if (!colors) return NULL;
    CGContextRef context = CGBitmapContextCreate(NULL,width,height,8,0,colors,
                                                 kCGBitmapByteOrder32Big | kCGImageAlphaPremultipliedLast);
    CGColorSpaceRelease(colors);
    if (!context) return NULL;
    @try {
        CGContextSetRGBFillColor(context,1,1,1,1);
        CGContextFillRect(context,CGRectMake(0,0,width,height));
        CGContextScaleCTM(context,scale,scale);
        CGRect dest = {CGPointZero,points};
        CGContextConcatCTM(context,CGPDFPageGetDrawingTransform(ref,kCGPDFCropBox,dest,0,true));
        CGContextDrawPDFPage(context,ref);
        return CGBitmapContextCreateImage(context);
    } @finally {
        CGContextRelease(context);
    }
}

static NSString *recognize(CGImageRef image, NSArray<NSString *> *languages, size_t limit,
                           unsigned *flags) {
    VNRecognizeTextRequest *request = [VNRecognizeTextRequest new];
    request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
    request.recognitionLanguages = languages;
    request.usesLanguageCorrection = NO;
    if (@available(macOS 13.0, *)) request.automaticallyDetectsLanguage = YES;
    VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:image options:@{}];
    if (![handler performRequests:@[request] error:nil]) return nil;
    NSMutableString *lines = [NSMutableString string];
    for (VNRecognizedTextObservation *line in request.results) {
        NSString *candidate = [line topCandidates:1].firstObject.string;
        if (!candidate.length) continue;
        if (lines.length) [lines appendString:@"\n"];
        [lines appendString:candidate];
        if (lines.length > limit) {
            *flags |= PawClipped;
            break;
        }
    }
    return lines;
}

int paw_ocr_page(void *handle, size_t index, int preferEmbedded, uint8_t *buffer,
                 size_t capacity, size_t *length, unsigned *flags) {
    @autoreleasepool {
        CGImageRef pixels = NULL;
        @try {
            *length = 0;
            *flags = 0;
            PawPageSource *source = (__bridge PawPageSource *)handle;
            if (!source || index >= (source.pdf ? source.pdf.pageCount : 1)) return PawInvalid;
            PDFPage *page = [source.pdf pageAtIndex:index];
            if (source.pdf) {
                switch (paw_pdf_annotations(page.pageRef)) {
                    case PawAnnotationsInvalid: return PawInvalid;
                    case PawAnnotationsRedacted: return PawRedaction;
                    case PawAnnotationsValid: break;
                }
            }
            NSString *text = nil;
            if (preferEmbedded && page) {
                text = [page.string stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
                if (text.length) *flags |= PawEmbedded;
            }
            if (!text.length) {
                if (!source.languages.count) return PawLanguage;
                pixels = source.pdf ? raster(page) : photo(source.image);
                if (!pixels) return PawRender;
                text = recognize(pixels,source.languages,capacity,flags);
                if (!text) return PawRecognition;
            }
            if (!text.length) return 0;
            NSRange remaining = NSMakeRange(0,0);
            BOOL success = [text getBytes:buffer maxLength:capacity usedLength:length
                                 encoding:NSUTF8StringEncoding options:0
                                    range:NSMakeRange(0,text.length) remainingRange:&remaining];
            if (!success || *length > capacity) return PawRecognition;
            if (remaining.length) *flags |= PawClipped;
            return 0;
        } @catch (NSException *exception) {
            return PawInvalid;
        } @finally {
            if (pixels) CGImageRelease(pixels);
        }
    }
}
