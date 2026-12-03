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

double Uptime() {
  return base::TimeTicks::Now().since_origin().InSecondsF();
}

}

ControlTokenRotation::ControlTokenRotation(base::RepeatingClosure rotate)
    : clock_(IdleTokenSeconds()), rotate_(std::move(rotate)) {}

ControlTokenRotation::~ControlTokenRotation() = default;

void ControlTokenRotation::Issued() {
  clock_.Issued(Uptime());
  Arm();
}

void ControlTokenRotation::Connections(size_t count) {
  clock_.Connections(count, Uptime());
  Arm();
}

void ControlTokenRotation::Stop() {
  timer_.Stop();
  clock_.Stopped();
}

void ControlTokenRotation::Arm() {
  timer_.Stop();
  const std::optional<double> at = clock_.RotateAt();
  if (!at) {
    return;
  }
  timer_.Start(FROM_HERE,
               std::max(base::Seconds(*at - Uptime()), base::TimeDelta()),
               base::BindOnce(&ControlTokenRotation::Fire,
                              base::Unretained(this)));
}

void ControlTokenRotation::Fire() {
  if (clock_.Due(Uptime())) {
    rotate_.Run();
    return;
  }
  Arm();
}

}
