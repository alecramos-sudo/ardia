#include <cstdio>
#include <cstdlib>

#include "chrome/browser/ardia/ac_unpacked_developer_mode.h"

namespace {

using ardia::UnpackedInstallsDeveloperMode;

int failures = 0;

void Expect(bool ok, const char* what) {
  if (!ok) {
    std::printf("FAIL %s\n", what);
    ++failures;
  }
}

void AFailedAddTurnsTheModeBackOff() {
  UnpackedInstallsDeveloperMode mode;
  Expect(mode.Begin(false), "an add with the mode off turns it on");
  Expect(mode.Settle(false), "the add failing with nothing unpacked installed turns it off again");
  Expect(mode.idle(), "nothing is pending afterwards");
}

void ASuccessfulAddKeepsTheMode() {
  UnpackedInstallsDeveloperMode mode;
  mode.Begin(false);
  Expect(!mode.Settle(true), "an add that installed keeps the mode on");
}

void AModeTheUserHadOnStaysOn() {
  UnpackedInstallsDeveloperMode mode;
  Expect(!mode.Begin(true), "an add with the mode already on doesn't turn it on");
  Expect(!mode.Settle(false), "a failed add doesn't turn off a mode the user had on");
}

void OverlappingAddsSettleTogether() {
  UnpackedInstallsDeveloperMode mode;
  Expect(mode.Begin(false), "A turns the mode on");
  Expect(!mode.Begin(true), "B starts with the mode already on");
  Expect(!mode.Settle(false), "A failing while B is pending keeps the mode on");
  Expect(!mode.Settle(true), "B succeeding keeps the mode on");
  Expect(mode.idle(), "both settled");
}

void OverlappingFailuresRestoreOnlyAtTheEnd() {
  UnpackedInstallsDeveloperMode mode;
  mode.Begin(false);
  mode.Begin(true);
  Expect(!mode.Settle(false), "the first failure doesn't turn the mode off while another add is pending");
  Expect(mode.Settle(false), "the last failure, with nothing unpacked installed, turns it off");
}

void ASettleWithNothingPendingIsHarmless() {
  UnpackedInstallsDeveloperMode mode;
  Expect(!mode.Settle(false), "a stray settle turns nothing off");
  Expect(mode.idle(), "and leaves nothing pending");
}

}

int main() {
  AFailedAddTurnsTheModeBackOff();
  ASuccessfulAddKeepsTheMode();
  AModeTheUserHadOnStaysOn();
  OverlappingAddsSettleTogether();
  OverlappingFailuresRestoreOnlyAtTheEnd();
  ASettleWithNothingPendingIsHarmless();
  if (failures) {
    std::printf("%d failures\n", failures);
    return EXIT_FAILURE;
  }
  std::printf("unpacked developer mode scenarios passed\n");
  return EXIT_SUCCESS;
}
