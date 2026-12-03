// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_UNPACKED_INSTALLS_H_
#define CHROME_BROWSER_ARDIA_AC_UNPACKED_INSTALLS_H_

#include "base/functional/callback_helpers.h"

class Profile;

namespace ardia {

base::ScopedClosureRunner BeginUnpackedInstall(Profile* profile);

}

#endif
