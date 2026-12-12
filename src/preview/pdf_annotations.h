#pragma once
#include <CoreGraphics/CoreGraphics.h>
#include <string.h>

typedef enum {
    PawAnnotationsValid,
    PawAnnotationsInvalid,
    PawAnnotationsRedacted,
} PawAnnotationStatus;

// Text extraction and Core Graphics page rendering can both expose material
// under unapplied redactions. Resolve indirect references before either step.
static inline PawAnnotationStatus paw_pdf_annotations(CGPDFPageRef page) {
    CGPDFDictionaryRef dictionary = page ? CGPDFPageGetDictionary(page) : NULL;
    if (!dictionary) return PawAnnotationsInvalid;
    CGPDFObjectRef value = NULL;
    if (!CGPDFDictionaryGetObject(dictionary, "Annots", &value)) return PawAnnotationsValid;
    if (!value) return PawAnnotationsInvalid;
    if (CGPDFObjectGetType(value) == kCGPDFObjectTypeNull) return PawAnnotationsValid;
    CGPDFArrayRef annotations = NULL;
    if (!CGPDFObjectGetValue(value, kCGPDFObjectTypeArray, &annotations) || !annotations)
        return PawAnnotationsInvalid;
    size_t count = CGPDFArrayGetCount(annotations);
    if (count > 4096) return PawAnnotationsInvalid;
    for (size_t i = 0; i < count; i++) {
        CGPDFDictionaryRef item = NULL;
        const char *subtype = NULL;
        if (!CGPDFArrayGetDictionary(annotations, i, &item) || !item ||
            !CGPDFDictionaryGetName(item, "Subtype", &subtype) || !subtype)
            return PawAnnotationsInvalid;
        if (strcmp(subtype, "Redact") == 0) return PawAnnotationsRedacted;
    }
    return PawAnnotationsValid;
}
