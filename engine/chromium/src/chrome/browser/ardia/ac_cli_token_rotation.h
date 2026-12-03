// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_ROTATION_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_ROTATION_H_

#include <cstddef>

#include "base/functional/callback.h"
#include "base/timer/timer.h"
#include "chrome/browser/ardia/ac_cli_token_idle.h"

namespace ardia {

class ControlTokenRotation {
 public:
  explicit ControlTokenRotation(base::RepeatingClosure rotate);
  ~ControlTokenRotation();
  ControlTokenRotation(const ControlTokenRotation&) = delete;
  ControlTokenRotation& operator=(const ControlTokenRotation&) = delete;

  void Issued();
  void Connections(size_t count);
  void Stop();

 private:
  void Arm();
  void Fire();

  ControlTokenIdleClock clock_;
  base::OneShotTimer timer_;
  base::RepeatingClosure rotate_;
};

}

#endif
