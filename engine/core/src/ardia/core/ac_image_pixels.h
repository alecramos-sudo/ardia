#ifndef ARDIA_CORE_AC_IMAGE_PIXELS_H_
#define ARDIA_CORE_AC_IMAGE_PIXELS_H_

#import <Foundation/Foundation.h>

class SkBitmap;

namespace ardiacore {

using PixelsCompletion = void (^)(NSData* _Nullable rgba, NSInteger width, NSInteger height);

void AnswerPixels(PixelsCompletion _Nonnull completion, const SkBitmap& bitmap, int most_pixels);

}

#endif
