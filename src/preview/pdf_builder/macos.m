#include "../pdf_annotations.h"
// The PDF helper receives bytes only. No path, URL, script or annotation action is opened.
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ImageIO/ImageIO.h>
#include <string.h>

enum { Invalid = 1, Protected = 2, TooLarge = 3, Verify = 4, Unavailable = 5, Redactions = 6 };
enum { MaxPages = 200, MaxOutput = 96 * 1024 * 1024, Width = 104, Height = 136 };
static const size_t ThumbBytes = Width * Height * 4;

@interface PawPDFSource : NSObject {
@public
    CGPDFDocumentRef pdf;
    CGImageSourceRef picture;
}
@end
@implementation PawPDFSource
- (void)dealloc {
    if (pdf) CGPDFDocumentRelease(pdf);
    if (picture) CFRelease(picture);
}
@end

@interface PawPDFPage : NSObject
@property(nonatomic, strong) PawPDFSource *owner;
@property(nonatomic) size_t number;
@property(nonatomic) CGRect box;
@end
@implementation PawPDFPage
@end

@interface PawPDFBook : NSObject
@property(nonatomic, strong) NSMutableArray<PawPDFPage *> *pages;
@property(nonatomic, strong) NSMutableData *output;
@property(nonatomic) BOOL overflow;
@end
@implementation PawPDFBook
@end

static CGPDFDocumentRef document(NSData *bytes) CF_RETURNS_RETAINED {
    CGDataProviderRef data = CGDataProviderCreateWithCFData((__bridge CFDataRef)bytes);
    if (!data) return NULL;
    CGPDFDocumentRef pdf = CGPDFDocumentCreateWithProvider(data);
    CGDataProviderRelease(data);
    return pdf;
}

static CGRect bounds(CGPDFPageRef page) {
    CGRect crop = CGRectIntersection(CGPDFPageGetBoxRect(page,kCGPDFMediaBox),
                                    CGPDFPageGetBoxRect(page,kCGPDFCropBox));
    if (CGRectIsNull(crop) || CGRectIsEmpty(crop)) return CGRectZero;
    CGSize size = crop.size;
    if (CGPDFPageGetRotationAngle(page) % 180) size = CGSizeMake(size.height,size.width);
    return (CGRect){CGPointZero,size};
}

static BOOL sane(CGRect box) {
    return isfinite(box.size.width) && isfinite(box.size.height) &&
           box.size.width >= 1 && box.size.height >= 1 &&
           box.size.width <= 14400 && box.size.height <= 14400;
}

static CGImageRef decode(CGImageSourceRef picture) CF_RETURNS_RETAINED {
    NSDictionary *options = @{(id)kCGImageSourceCreateThumbnailFromImageAlways:@YES,
                              (id)kCGImageSourceCreateThumbnailWithTransform:@YES,
                              (id)kCGImageSourceThumbnailMaxPixelSize:@4096,
                              (id)kCGImageSourceShouldCacheImmediately:@YES};
    CGImageRef result = CGImageSourceCreateThumbnailAtIndex(picture,0,(__bridge CFDictionaryRef)options);
    if (result && (CGImageGetWidth(result)>4096 || CGImageGetHeight(result)>4096 ||
                   CGImageSourceGetStatusAtIndex(picture,0)!=kCGImageStatusComplete)) {
        CGImageRelease(result);
        return NULL;
    }
    return result;
}

static int append(PawPDFBook *book, NSData *bytes, BOOL isPDF, size_t *count) {
    PawPDFSource *source = [PawPDFSource new];
    if (isPDF) {
        source->pdf = document(bytes);
        if (!source->pdf) return Invalid;
        if (CGPDFDocumentIsEncrypted(source->pdf) || !CGPDFDocumentIsUnlocked(source->pdf) ||
            !CGPDFDocumentAllowsCopying(source->pdf) || !CGPDFDocumentAllowsPrinting(source->pdf))
            return Protected;
        size_t pages = CGPDFDocumentGetNumberOfPages(source->pdf);
        if (!pages) return Invalid;
        if (pages > MaxPages - book.pages.count) return TooLarge;
        for (size_t i=1;i<=pages;i++) {
            CGPDFPageRef input = CGPDFDocumentGetPage(source->pdf,i);
            if (!input) return Invalid;
            switch (paw_pdf_annotations(input)) {
                case PawAnnotationsInvalid: return Invalid;
                case PawAnnotationsRedacted: return Redactions;
                case PawAnnotationsValid: break;
            }
            PawPDFPage *page = [PawPDFPage new];
            page.owner=source;
            page.number=i;
            page.box=bounds(input);
            if (!sane(page.box)) return Invalid;
            [book.pages addObject:page];
        }
        *count=pages;
    } else {
        if (book.pages.count >= MaxPages) return TooLarge;
        source->picture = CGImageSourceCreateWithData((__bridge CFDataRef)bytes,NULL);
        if (!source->picture || CGImageSourceGetCount(source->picture)!=1) return Invalid;
        NSString *type = (__bridge NSString *)CGImageSourceGetType(source->picture);
        if (!type || ![@[@"public.jpeg",@"public.png",@"public.heic",@"public.heif",@"public.tiff"] containsObject:type])
            return Invalid;
        NSDictionary *meta = CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source->picture,0,NULL));
        double w = [meta[(id)kCGImagePropertyPixelWidth] doubleValue];
        double h = [meta[(id)kCGImagePropertyPixelHeight] doubleValue];
        if (!(w>0 && h>0 && w<=32000 && h<=32000 && w*h<=32000000)) return TooLarge;
        CGImageRef image = decode(source->picture);
        if (!image) return Invalid;
        PawPDFPage *page = [PawPDFPage new];
        page.owner=source;
        page.box=CGRectMake(0,0,MAX(1,CGImageGetWidth(image)*0.5),MAX(1,CGImageGetHeight(image)*0.5));
        CGImageRelease(image);
        [book.pages addObject:page];
        *count=1;
    }
    return 0;
}

static BOOL draw(PawPDFPage *page, CGContextRef context) {
    CGContextSaveGState(context);
    CGContextClipToRect(context,page.box);
    BOOL ok=NO;
    if (page.owner->pdf) {
        CGPDFPageRef input=CGPDFDocumentGetPage(page.owner->pdf,page.number);
        if (input) {
            CGAffineTransform matrix=CGPDFPageGetDrawingTransform(input,kCGPDFCropBox,page.box,0,true);
            CGContextConcatCTM(context,matrix);
            CGContextDrawPDFPage(context,input);
            ok=YES;
        }
    } else {
        CGImageRef image=decode(page.owner->picture);
        if (image) {
            CGContextDrawImage(context,page.box,image);
            CGImageRelease(image);
            ok=YES;
        }
    }
    CGContextRestoreGState(context);
    return ok;
}

static BOOL thumbnail(PawPDFPage *page, uint8_t *pixels) {
    CGColorSpaceRef rgb=CGColorSpaceCreateDeviceRGB();
    if (!rgb) return NO;
    CGContextRef context=CGBitmapContextCreate(pixels,Width,Height,8,Width*4,rgb,
        kCGBitmapByteOrder32Big | kCGImageAlphaPremultipliedLast);
    CGColorSpaceRelease(rgb);
    if (!context) return NO;
    CGSize size=page.box.size;
    CGFloat scale=MIN(Width/size.width,Height/size.height);
    CGContextSetRGBFillColor(context,1,1,1,1);
    CGContextFillRect(context,CGRectMake(0,0,Width,Height));
    CGContextTranslateCTM(context,(Width-scale*size.width)/2,(Height-scale*size.height)/2);
    CGContextScaleCTM(context,scale,scale);
    BOOL ok=draw(page,context);
    CGContextRelease(context);
    return ok;
}

static size_t consume(void *info, const void *bytes, size_t count) {
    PawPDFBook *book=(__bridge PawPDFBook *)info;
    if (count > MaxOutput-book.output.length) book.overflow=YES;
    if (!book.overflow) [book.output appendBytes:bytes length:count];
    return count;
}

static BOOL matches(PawPDFBook *book,const size_t *order,size_t count) {
    PawPDFSource *saved=[PawPDFSource new];
    saved->pdf=document(book.output);
    if (!saved->pdf || CGPDFDocumentGetNumberOfPages(saved->pdf)!=count) return NO;
    NSMutableData *before=[NSMutableData dataWithLength:ThumbBytes];
    NSMutableData *after=[NSMutableData dataWithLength:ThumbBytes];
    for (size_t i=0;i<count;i++) @autoreleasepool {
        CGPDFPageRef page=CGPDFDocumentGetPage(saved->pdf,i+1);
        if (!page) return NO;
        PawPDFPage *actual=[PawPDFPage new];
        actual.owner=saved;
        actual.number=i+1;
        actual.box=bounds(page);
        PawPDFPage *expected=book.pages[order[i]];
        if (!sane(actual.box) ||
            fabs(actual.box.size.width-expected.box.size.width)>0.1 ||
            fabs(actual.box.size.height-expected.box.size.height)>0.1 ||
            !thumbnail(expected,before.mutableBytes) || !thumbnail(actual,after.mutableBytes)) return NO;
        const uint8_t *a=before.bytes, *b=after.bytes;
        // Core Graphics may resample an image or slightly change colors on export.
        size_t delta=0;
        for (size_t j=0;j<ThumbBytes;j++) delta+=(size_t)abs((int)a[j]-(int)b[j]);
        if (delta>Width*Height*3*8) return NO;
    }
    return YES;
}

static int encode(PawPDFBook *book,const size_t *order,size_t count) {
    if (!count || count>book.pages.count) return Invalid;
    BOOL seen[MaxPages]={0};
    for (size_t i=0;i<count;i++){
        if (order[i]>=book.pages.count || seen[order[i]]) return Invalid;
        seen[order[i]]=YES;
    }
    book.output=[NSMutableData new];
    book.overflow=NO;
    CGDataConsumerCallbacks callbacks={consume,NULL};
    CGDataConsumerRef consumer=CGDataConsumerCreate((__bridge void *)book,&callbacks);
    if (!consumer) return Unavailable;
    CGRect box=book.pages[order[0]].box;
    CGContextRef output=CGPDFContextCreate(consumer,&box,NULL);
    CGDataConsumerRelease(consumer);
    if (!output) return Unavailable;
    BOOL ok=YES;
    for (size_t i=0;i<count && ok && !book.overflow;i++) @autoreleasepool {
        PawPDFPage *page=book.pages[order[i]];
        CGRect rect=page.box;
        NSDictionary *info=@{(id)kCGPDFContextMediaBox:[NSData dataWithBytes:&rect length:sizeof(rect)]};
        CGPDFContextBeginPage(output,(__bridge CFDictionaryRef)info);
        ok=draw(page,output);
        CGPDFContextEndPage(output);
    }
    CGPDFContextClose(output);
    CGContextRelease(output);
    if (book.overflow) return TooLarge;
    return ok && matches(book,order,count) ? 0 : Verify;
}

void *paw_book_new(void) {
    @autoreleasepool {
        PawPDFBook *book=[PawPDFBook new];
        book.pages=[NSMutableArray new];
        return (__bridge_retained void *)book;
    }
}
void paw_book_drop(void *handle) {
    @autoreleasepool { (void)CFBridgingRelease(handle); }
}

int paw_book_add(void *handle,const uint8_t *bytes,size_t size,int pdf,size_t *count) {
    @autoreleasepool {
        @try { return append((__bridge PawPDFBook *)handle,[NSData dataWithBytes:bytes length:size],pdf!=0,count); }
        @catch(NSException *exception) { return Invalid; }
    }
}

int paw_book_thumb(void *handle,size_t index,uint8_t *pixels,size_t length) {
    @autoreleasepool {
        @try {
            PawPDFBook *book=(__bridge PawPDFBook *)handle;
            if (length!=ThumbBytes || index>=book.pages.count) return Invalid;
            return thumbnail(book.pages[index],pixels) ? 0 : Invalid;
        } @catch(NSException *exception) { return Invalid; }
    }
}

int paw_book_export(void *handle,const size_t *order,size_t count,const uint8_t **bytes,size_t *size) {
    @autoreleasepool {
        @try {
            PawPDFBook *book=(__bridge PawPDFBook *)handle;
            int status=encode(book,order,count);
            if (status) return status;
            *bytes=book.output.bytes;
            *size=book.output.length;
            return 0;
        } @catch(NSException *exception) { return Invalid; }
    }
}
