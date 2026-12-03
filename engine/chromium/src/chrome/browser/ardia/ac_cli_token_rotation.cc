// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_token_rotation.h"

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

double WallSeconds() {
  return base::Time::Now().InSecondsFSinceUnixEpoch();
}

}

ControlToken::ControlToken(base::RepeatingClosure publish)
    : life_(IdleTokenSeconds()), publish_(std::move(publish)) {}

ControlToken::~ControlToken() = default;

void ControlToken::Issue() {
  republish_timer_.Stop();
  life_.Issue(NewControlToken(), WallSeconds());
  Arm();
}

void ControlToken::Clear() {
  idle_timer_.Stop();
  republish_timer_.Stop();
  life_.Clear();
}

void ControlToken::Connections(size_t count) {
  life_.Connections(count, WallSeconds());
  Arm();
}

void ControlToken::ExpireIfDue() {
  const double now = WallSeconds();
  if (!life_.Due(now)) {
    return Arm();
  }
  republish_timer_.Stop();
  life_.Rotate(NewControlToken(), now);
  Arm();
  publish_.Run();
}

void ControlToken::Published(std::string_view token, bool written) {
  const std::optional<double> retry = life_.Published(token, written);
  if (retry) {
    republish_timer_.Start(FROM_HERE, base::Seconds(*retry), publish_);
  }
}

bool ControlToken::Accepts(std::string_view token) const {
  return life_.Accepts(token, WallSeconds());
}

void ControlToken::Arm() {
  idle_timer_.Stop();
  const std::optional<double> at = life_.RotateAt();
  if (!at) {
    return;
  }
  idle_timer_.Start(
      FROM_HERE, std::max(base::Seconds(*at - WallSeconds()), base::TimeDelta()),
      base::BindOnce(&ControlToken::ExpireIfDue, base::Unretained(this)));
}

}
