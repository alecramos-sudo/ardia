// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_token_rotation.h"

#include "build/build_config.h"

#if BUILDFLAG(IS_APPLE)
#include <mach/mach_time.h>
#elif BUILDFLAG(IS_WIN)
#include <windows.h>
#else
#include <time.h>
#endif

#include <algorithm>
#include <optional>
#include <string>
#include <utility>

#include "ardia/core/ac_launch_switches.h"
#include "base/functional/bind.h"
#include "base/strings/string_number_conversions.h"
#include "base/time/time.h"
#include "chrome/browser/ardia/ac_cli_control_file.h"

namespace ardia {
namespace {

double IdleTokenSeconds() {
  double seconds = 0;
  const std::optional<std::string> test =
      ardiacore::TestValue("cliTokenIdleSeconds");
  return test && base::StringToDouble(*test, &seconds) && seconds > 0
             ? seconds
             : kControlTokenIdleSeconds;
}

std::optional<double> SecondsCountingSleep() {
#if BUILDFLAG(IS_APPLE)
  static const mach_timebase_info_data_t timebase = [] {
    mach_timebase_info_data_t info = {0, 0};
    mach_timebase_info(&info);
    return info;
  }();
  if (timebase.denom == 0) {
    return std::nullopt;
  }
  return static_cast<double>(mach_continuous_time()) * timebase.numer /
         timebase.denom / 1e9;
#elif BUILDFLAG(IS_WIN)
  return static_cast<double>(GetTickCount64()) / 1e3;
#else
  struct timespec now;
  if (clock_gettime(CLOCK_BOOTTIME, &now) != 0) {
    return std::nullopt;
  }
  return static_cast<double>(now.tv_sec) + now.tv_nsec / 1e9;
#endif
}

}

ControlToken::ControlToken(base::RepeatingClosure publish)
    : life_(IdleTokenSeconds()), publish_(std::move(publish)) {}

ControlToken::~ControlToken() = default;

void ControlToken::Issue() {
  idle_timer_.Stop();
  republish_timer_.Stop();
  life_.Issue(NewControlToken());
}

void ControlToken::Clear() {
  idle_timer_.Stop();
  republish_timer_.Stop();
  life_.Clear();
}

void ControlToken::Connections(size_t count) {
  life_.Connections(count, SecondsCountingSleep());
  Arm();
}

void ControlToken::ExpireIfDue() {
  const std::optional<double> now = SecondsCountingSleep();
  if (!life_.Due(now)) {
    return Arm();
  }
  republish_timer_.Stop();
  life_.Rotate(NewControlToken(), now);
  Arm();
  publish_.Run();
}

void ControlToken::Published(std::string_view token, bool written) {
  if (written) {
    life_.StartClock(SecondsCountingSleep());
    Arm();
  }
  const std::optional<double> retry = life_.Published(token, written);
  if (retry) {
    republish_timer_.Start(FROM_HERE, base::Seconds(*retry), publish_);
  }
}

bool ControlToken::Accepts(std::string_view token) {
  return life_.Accepts(token, SecondsCountingSleep());
}

void ControlToken::Arm() {
  idle_timer_.Stop();
  const std::optional<double> at = life_.RotateAt();
  if (!at) {
    return;
  }
  const std::optional<double> now = SecondsCountingSleep();
  idle_timer_.Start(
      FROM_HERE,
      now ? std::max(base::Seconds(*at - *now), base::TimeDelta())
          : base::Seconds(1),
      base::BindOnce(&ControlToken::ExpireIfDue, base::Unretained(this)));
}

}
