// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_IDLE_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_IDLE_H_

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <optional>
#include <string>
#include <string_view>
#include <utility>

namespace ardia {

inline constexpr double kControlTokenIdleSeconds = 15 * 60;
inline constexpr double kRetiringTokenGraceSeconds = 10;
inline constexpr double kRepublishFirstDelaySeconds = 1;
inline constexpr double kRepublishMostDelaySeconds = 5 * 60;

class ControlTokenLife {
 public:
  explicit ControlTokenLife(double idle_seconds)
      : idle_seconds_(idle_seconds) {}

  void Issue(std::string token) {
    Clear();
    live_ = true;
    current_ = std::move(token);
  }

  void Clear() {
    live_ = false;
    ticking_ = false;
    connections_ = 0;
    current_.clear();
    retiring_.clear();
    republish_delay_ = 0;
  }

  void StartClock(std::optional<double> reading) {
    const double now = SeenOrLatest(reading);
    if (live_ && !ticking_) {
      ticking_ = true;
      idle_since_ = now;
    }
  }

  void Connections(size_t count, std::optional<double> reading) {
    const double now = SeenOrLatest(reading);
    if (count == 0 && connections_ != 0) {
      idle_since_ = now;
    }
    connections_ = count;
  }

  std::optional<double> RotateAt() const {
    if (!live_ || !ticking_ || connections_ != 0) {
      return std::nullopt;
    }
    return idle_since_ + idle_seconds_;
  }

  bool Due(std::optional<double> reading) {
    const std::optional<double> now = Seen(reading);
    const std::optional<double> at = RotateAt();
    return now && at && *now >= *at;
  }

  void Rotate(std::string fresh, std::optional<double> reading) {
    const double now = SeenOrLatest(reading);
    const double retire_until =
        std::min(now, idle_since_ + idle_seconds_) + kRetiringTokenGraceSeconds;
    if (now <= retire_until) {
      retiring_ = std::move(current_);
      retiring_until_ = retire_until;
    } else {
      retiring_.clear();
    }
    current_ = std::move(fresh);
    idle_since_ = now;
  }

  bool Accepts(std::string_view token, std::optional<double> reading) {
    const std::optional<double> now = Seen(reading);
    if (!now) {
      return false;
    }
    if (!retiring_.empty() && *now > retiring_until_) {
      retiring_.clear();
    }
    if (!live_ || token.empty()) {
      return false;
    }
    return SameToken(token, current_) ||
           (!retiring_.empty() && SameToken(token, retiring_));
  }

  std::optional<double> Published(std::string_view token, bool written) {
    if (!live_ || token != current_) {
      return std::nullopt;
    }
    retiring_.clear();
    if (written) {
      republish_delay_ = 0;
      return std::nullopt;
    }
    republish_delay_ =
        republish_delay_ == 0
            ? kRepublishFirstDelaySeconds
            : std::min(republish_delay_ * 2, kRepublishMostDelaySeconds);
    return republish_delay_;
  }

  const std::string& current() const { return current_; }

 private:
  static bool SameToken(std::string_view a, std::string_view b) {
    if (a.size() != b.size() || b.empty()) {
      return false;
    }
    unsigned char differ = 0;
    for (size_t i = 0; i < a.size(); i++) {
      differ |= static_cast<unsigned char>(a[i] ^ b[i]);
    }
    return differ == 0;
  }

  std::optional<double> Seen(std::optional<double> reading) {
    if (!reading || !std::isfinite(*reading)) {
      return std::nullopt;
    }
    latest_ = std::max(latest_, *reading);
    return latest_;
  }

  double SeenOrLatest(std::optional<double> reading) {
    return Seen(reading).value_or(latest_);
  }

  double idle_seconds_;
  bool live_ = false;
  bool ticking_ = false;
  double latest_ = 0;
  size_t connections_ = 0;
  double idle_since_ = 0;
  std::string current_;
  std::string retiring_;
  double retiring_until_ = 0;
  double republish_delay_ = 0;
};

}

#endif
