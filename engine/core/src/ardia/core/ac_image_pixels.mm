#include "ardia/core/ac_image_pixels.h"

#include <algorithm>
#include <cstdint>

#include "skia/ext/image_operations.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkImageInfo.h"

namespace ardiacore {

namespace {

SkBitmap Fitted(const SkBitmap& bitmap, int most_pixels) {
  const int longest = std::max(bitmap.width(), bitmap.height());
  if (longest <= most_pixels) {
    return bitmap;
  }
  const double scale = static_cast<double>(most_pixels) / longest;
  const int width = std::clamp(static_cast<int>(bitmap.width() * scale), 1, most_pixels);
  const int height = std::clamp(static_cast<int>(bitmap.height() * scale), 1, most_pixels);
  return skia::ImageOperations::Resize(bitmap, skia::ImageOperations::RESIZE_GOOD, width, height);
}

}

void AnswerPixels(PixelsCompletion completion, const SkBitmap& bitmap, int most_pixels) {
  NSData* rgba = nil;
  NSInteger width = 0;
  NSInteger height = 0;
  if (!bitmap.drawsNothing() && most_pixels > 0) {
    const SkBitmap fitted = Fitted(bitmap, most_pixels);
    const SkImageInfo info = SkImageInfo::Make(fitted.width(), fitted.height(),
                                               kRGBA_8888_SkColorType, kUnpremul_SkAlphaType);
    NSMutableData* pixels = [NSMutableData dataWithLength:info.computeMinByteSize()];
    if (!fitted.drawsNothing() && pixels &&
        fitted.readPixels(info, pixels.mutableBytes, info.minRowBytes(), 0, 0)) {
      rgba = pixels;
      width = fitted.width();
      height = fitted.height();
    }
  }
  dispatch_async(dispatch_get_main_queue(), ^{
    completion(rgba, width, height);
  });
}

}
