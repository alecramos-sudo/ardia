// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_ROTATION_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TOKEN_ROTATION_H_

#include <cstddef>
#include <string>
#include <string_view>

#include "base/functional/callback.h"
#include "base/timer/timer.h"
#include "chrome/browser/ardia/ac_cli_token_idle.h"

namespace ardia {

class ControlToken {
 public:
  explicit ControlToken(base::RepeatingClosure publish);
  ~ControlToken();
  ControlToken(const ControlToken&) = delete;
  ControlToken& operator=(const ControlToken&) = delete;

  void Issue();
  void Clear();
  void Connections(size_t count);
  void ExpireIfDue();
  void Published(std::string_view token, bool written);
  bool Accepts(std::string_view token) const;
  const std::string& current() const { return life_.current(); }

 private:
  void Arm();

  ControlTokenLife life_;
  base::OneShotTimer idle_timer_;
  base::OneShotTimer republish_timer_;
  base::RepeatingClosure publish_;
};

}

#endif
