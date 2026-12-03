// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_UNPACKED_DEVELOPER_MODE_H_
#define CHROME_BROWSER_ARDIA_AC_UNPACKED_DEVELOPER_MODE_H_

namespace ardia {

class UnpackedInstallsDeveloperMode {
 public:
  bool Begin(bool developer_mode_on) {
    if (pending_++ == 0) {
      restore_off_ = !developer_mode_on;
    }
    return !developer_mode_on;
  }

  bool Settle(bool unpacked_installed) {
    if (pending_ == 0) {
      return false;
    }
    pending_--;
    return pending_ == 0 && restore_off_ && !unpacked_installed;
  }

  bool Abandon(bool unpacked_installed) {
    if (pending_ == 0) {
      return false;
    }
    pending_ = 0;
    return restore_off_ && !unpacked_installed;
  }

  bool idle() const { return pending_ == 0; }

 private:
  int pending_ = 0;
  bool restore_off_ = false;
};

}

#endif
