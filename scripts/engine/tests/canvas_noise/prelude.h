#ifndef ARDIA_CANVAS_NOISE_PRELUDE_H_
#define ARDIA_CANVAS_NOISE_PRELUDE_H_

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <limits>
#include <optional>
#include <span>
#include <utility>

namespace base {

template <typename T, std::size_t N = std::dynamic_extent>
using span = std::span<T, N>;

template <typename Dst, typename Src>
Dst checked_cast(Src value) {
  if (!std::in_range<Dst>(value)) {
    std::abort();
  }
  return static_cast<Dst>(value);
}

}

using SkHalf = uint16_t;

class HeliumNoiseHash {
 public:
  explicit HeliumNoiseHash(uint64_t seed) : state_(seed) {}

  int GetValueBelow(const int max_value) {
    if (max_value <= 0) {
      return 0;
    }
    ++draws_;
    state_ = state_ * 6364136223846793005ULL + 1442695040888963407ULL;
    return static_cast<int>((state_ >> 33) % static_cast<uint64_t>(max_value));
  }

  int draws() const { return draws_; }

  bool operator==(const HeliumNoiseHash&) const = default;

 private:
  uint64_t state_;
  int draws_ = 0;
};

#endif
