#include <bit>
#include <cstdio>
#include <vector>

#include "prelude.h"

namespace helium_before {
#include "before.inc"
}

namespace ardia_after {
#include "after.inc"
}

namespace {

constexpr float kScale = 1.0f / 255.0f;
constexpr float kLowestNoised = 1 * kScale;
constexpr float kHighestNoised = 254 * kScale;

struct Tally {
  long checks = 0;
  long failures = 0;
  long byte_limits = 0;
  long byte_limits_helium_moved = 0;
  long byte_noised = 0;
  long float_limits = 0;
  long float_limits_helium_moved = 0;
  long float_near_limits = 0;
  long float_noised = 0;
  long float_extended = 0;
  long float_extended_noised = 0;
  long alpha_draws_skipped = 0;
};

Tally tally;

void Expect(bool ok, const char* what, int channel, double input, double helium, double ardia) {
  ++tally.checks;
  if (ok) {
    return;
  }
  if (++tally.failures <= 20) {
    std::printf("FAIL %s: channel %d input %.9g helium %.9g ardia %.9g\n", what, channel, input, helium, ardia);
  }
}

bool SameBits(float a, float b) {
  return std::bit_cast<uint32_t>(a) == std::bit_cast<uint32_t>(b);
}

long Quantized(float value) {
  return std::clamp(std::lround(value * 255.0f), 0L, 255L);
}

void CheckBytePixel(const std::array<uint8_t, 4>& input, const std::array<int, 3>& rgb_noise, uint64_t seed) {
  std::array<uint8_t, 4> helium = input;
  std::array<uint8_t, 4> ardia = input;
  HeliumNoiseHash helium_hash(seed);
  HeliumNoiseHash ardia_hash(seed);
  helium_before::HeliumNoisePixel(base::span<uint8_t, 4>(helium), helium_hash, rgb_noise);
  ardia_after::HeliumNoisePixel(base::span<uint8_t, 4>(ardia), ardia_hash, rgb_noise);
  Expect(helium_hash == ardia_hash, "byte pixel draws the same hash sequence", -1, static_cast<double>(seed),
         helium_hash.draws(), ardia_hash.draws());
  for (int i = 0; i < 4; ++i) {
    const int value = input[i];
    const int max_noise = i == 3 ? 1 : 2;
    if (value == 0 || value == 255) {
      ++tally.byte_limits;
      tally.byte_limits_helium_moved += helium[i] != value;
      Expect(ardia[i] == value, "byte channel at 0 or 255 keeps its value", i, value, helium[i], ardia[i]);
      continue;
    }
    tally.byte_noised += ardia[i] != value;
    Expect(ardia[i] >= 1 && ardia[i] <= 254, "noised byte channel stays off 0 and 255", i, value, helium[i], ardia[i]);
    Expect(ardia[i] == std::clamp<int>(helium[i], 1, 254), "byte channel keeps Helium's noise", i, value, helium[i],
           ardia[i]);
    Expect(std::abs(ardia[i] - value) <= max_noise, "byte noise stays within its bound", i, value, helium[i],
           ardia[i]);
  }
}

void CheckBytePixels() {
  for (int value = 0; value < 256; ++value) {
    for (int alpha = 0; alpha < 256; ++alpha) {
      for (int k = 0; k < 25; ++k) {
        const std::array<uint8_t, 4> input = {static_cast<uint8_t>(value), static_cast<uint8_t>(255 - value),
                                              static_cast<uint8_t>((value * 37 + alpha) & 255),
                                              static_cast<uint8_t>(alpha)};
        const std::array<int, 3> rgb_noise = {k % 5 - 2, k / 5 - 2, (k + value + alpha) % 5 - 2};
        CheckBytePixel(input, rgb_noise, (static_cast<uint64_t>(value) << 16) | (alpha << 8) | k);
      }
    }
  }
}

std::vector<float> FloatInputs() {
  std::vector<float> values;
  for (int k = 0; k <= 255; ++k) {
    values.push_back(k * kScale);
    values.push_back((k + 0.25f) * kScale);
    values.push_back((k - 0.25f) * kScale);
    values.push_back((k + 0.5f) * kScale);
    values.push_back(std::nextafter((k + 0.5f) * kScale, 0.0f));
  }
  const float infinity = std::numeric_limits<float>::infinity();
  for (float value : {-1.0f, -0.5f, -kScale, -std::numeric_limits<float>::denorm_min(),
                      std::numeric_limits<float>::denorm_min(), std::nextafter(1.0f, 0.0f),
                      std::nextafter(1.0f, 2.0f), 1.0f + kScale, 1.5f, 4.0f, 1e30f,
                      std::numeric_limits<float>::quiet_NaN(), infinity, -infinity}) {
    values.push_back(value);
  }
  return values;
}

bool AlphaHeldOnlyByArdia(float alpha) {
  if (!std::isfinite(alpha) || alpha <= 0.0f || alpha >= 1.0f) {
    return false;
  }
  const long quantized = Quantized(alpha);
  return quantized == 0 || quantized == 255;
}

void CheckFloatPixel(const std::array<float, 4>& input, const std::array<int, 3>& rgb_noise, uint64_t seed) {
  std::array<float, 4> helium = input;
  std::array<float, 4> ardia = input;
  HeliumNoiseHash helium_hash(seed);
  HeliumNoiseHash ardia_hash(seed);
  helium_before::HeliumNoiseFloatPixel(base::span<float, 4>(helium), helium_hash, rgb_noise);
  ardia_after::HeliumNoiseFloatPixel(base::span<float, 4>(ardia), ardia_hash, rgb_noise);
  if (AlphaHeldOnlyByArdia(input[3])) {
    ++tally.alpha_draws_skipped;
    Expect(ardia_hash.draws() == helium_hash.draws() - 1, "a held alpha skips only its own draw, the pixel's last", 3,
           input[3], helium_hash.draws(), ardia_hash.draws());
  } else {
    Expect(helium_hash == ardia_hash, "float pixel draws the same hash sequence", -1, static_cast<double>(seed),
           helium_hash.draws(), ardia_hash.draws());
  }
  for (int i = 0; i < 4; ++i) {
    const float value = input[i];
    const bool is_alpha = i == 3;
    if (!std::isfinite(value)) {
      Expect(SameBits(ardia[i], value) && SameBits(helium[i], value), "non-finite channel is left alone", i, value,
             helium[i], ardia[i]);
      continue;
    }
    if (is_alpha && (value <= 0.0f || value >= 1.0f)) {
      Expect(SameBits(ardia[i], std::clamp(value, 0.0f, 1.0f)) && SameBits(ardia[i], helium[i]),
             "alpha outside (0, 1) clamps as Helium does", i, value, helium[i], ardia[i]);
      continue;
    }
    if (value < 0.0f || value > 1.0f) {
      ++tally.float_extended;
      tally.float_extended_noised += !SameBits(ardia[i], value);
      Expect(SameBits(ardia[i], helium[i]), "extended-range channel keeps Helium's noise exactly", i, value, helium[i],
             ardia[i]);
      Expect(ardia[i] >= 0.0f, "extended-range channel stays at or above 0", i, value, helium[i], ardia[i]);
      continue;
    }
    const long quantized = Quantized(value);
    if (quantized == 0 || quantized == 255) {
      ++tally.float_limits;
      tally.float_limits_helium_moved += !SameBits(helium[i], value);
      Expect(SameBits(ardia[i], std::round(value)), "float channel that reads back as 0 or 255 is exactly 0 or 1", i,
             value, helium[i], ardia[i]);
      if (value != 0.0f && value != 1.0f) {
        ++tally.float_near_limits;
        Expect(!SameBits(ardia[i], value), "a near-limit float never reads back as its raw value", i, value, helium[i],
               ardia[i]);
      }
      continue;
    }
    tally.float_noised += !SameBits(ardia[i], value);
    Expect(ardia[i] >= kLowestNoised && ardia[i] <= kHighestNoised, "noised float channel stays inside [1, 254] / 255",
           i, value, helium[i], ardia[i]);
    Expect(SameBits(ardia[i], std::clamp(helium[i], kLowestNoised, kHighestNoised)),
           "float channel keeps Helium's noise", i, value, helium[i], ardia[i]);
    const long readback = Quantized(ardia[i]);
    Expect(readback >= 1 && readback <= 254, "noised float channel never reads back as 0 or 255", i, value, helium[i],
           ardia[i]);
  }
}

void CheckFloatPixels() {
  const std::vector<float> values = FloatInputs();
  const size_t count = values.size();
  for (size_t r = 0; r < count; ++r) {
    for (size_t a = 0; a < count; ++a) {
      for (int k = 0; k < 3; ++k) {
        const std::array<float, 4> input = {values[r], values[(r * 7 + a) % count], values[(r + a * 13) % count],
                                            values[a]};
        const std::array<int, 3> rgb_noise = {k * 2 - 2, static_cast<int>((r + k) % 5) - 2,
                                              static_cast<int>((a + 2 * k) % 5) - 2};
        CheckFloatPixel(input, rgb_noise, (static_cast<uint64_t>(r) << 24) | (a << 4) | k);
      }
    }
  }
}

}

int main() {
  CheckBytePixels();
  CheckFloatPixels();
  Expect(tally.byte_limits_helium_moved > 0, "Helium's own code moves byte channels at 0 or 255", -1, 0,
         tally.byte_limits_helium_moved, 0);
  Expect(tally.float_limits_helium_moved > 0, "Helium's own code moves float channels that read back as 0 or 255", -1,
         0, tally.float_limits_helium_moved, 0);
  Expect(tally.byte_noised > 0 && tally.float_noised > 0 && tally.float_extended_noised > 0,
         "other channels still get noise", -1, 0, 0, 0);
  Expect(tally.alpha_draws_skipped > 0, "held alphas were exercised", -1, 0, 0, 0);
  Expect(tally.float_near_limits > 0, "near-limit floats were exercised", -1, 0, 0, 0);
  std::printf(
      "byte channels at 0 or 255: %ld (Helium moved %ld); noised: %ld\n"
      "float channels reading back as 0 or 255: %ld (Helium moved %ld, near-limit %ld); noised: %ld; extended-range: "
      "%ld (noised %ld)\n",
      tally.byte_limits, tally.byte_limits_helium_moved, tally.byte_noised, tally.float_limits,
      tally.float_limits_helium_moved, tally.float_near_limits, tally.float_noised, tally.float_extended,
      tally.float_extended_noised);
  if (tally.failures) {
    std::printf("%ld of %ld checks failed\n", tally.failures, tally.checks);
    return 1;
  }
  std::printf("canvas noise limits: %ld checks passed\n", tally.checks);
  return 0;
}
