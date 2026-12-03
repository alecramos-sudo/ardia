// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_IDLE_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_IDLE_H_

#include <cstddef>
#include <optional>

namespace ardia {

inline constexpr double kControlTokenIdleSeconds = 15 * 60;

class ControlTokenIdleClock {
 public:
  explicit ControlTokenIdleClock(double idle_seconds)
      : idle_seconds_(idle_seconds) {}

  void Issued(double now) {
    live_ = true;
    idle_since_ = now;
  }

  void Connections(size_t count, double now) {
    if (count == 0 && connections_ != 0) {
      idle_since_ = now;
    }
    connections_ = count;
  }

  void Stopped() {
    live_ = false;
    connections_ = 0;
  }

  std::optional<double> RotateAt() const {
    if (!live_ || connections_ != 0) {
      return std::nullopt;
    }
    return idle_since_ + idle_seconds_;
  }

  bool Due(double now) const {
    const std::optional<double> at = RotateAt();
    return at && now >= *at;
  }

 private:
  double idle_seconds_;
  bool live_ = false;
  size_t connections_ = 0;
  double idle_since_ = 0;
};

}

#endif
