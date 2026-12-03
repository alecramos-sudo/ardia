#include <cstdio>
#include <cstdlib>
#include <optional>

#include "chrome/browser/ardia/ac_cli_token_idle.h"

namespace {

using ardia::ControlTokenIdleClock;

constexpr double kIdle = 900;

int failures = 0;

void Expect(bool ok, const char* what) {
  if (!ok) {
    std::printf("FAIL %s\n", what);
    ++failures;
  }
}

void NothingRotatesBeforeATokenIsIssued() {
  ControlTokenIdleClock clock(kIdle);
  Expect(!clock.RotateAt(), "no rotation is scheduled before the first token");
  Expect(!clock.Due(1e9), "nothing is due before the first token");
}

void AnIdleTokenRotatesAfterTheIdleTime() {
  ControlTokenIdleClock clock(kIdle);
  clock.Issued(100);
  Expect(clock.RotateAt() == std::optional<double>(100 + kIdle), "rotation is scheduled one idle time after issue");
  Expect(!clock.Due(100 + kIdle - 0.001), "just under the idle time is not due");
  Expect(clock.Due(100 + kIdle), "exactly the idle time is due");
}

void AConnectedClientHoldsTheToken() {
  ControlTokenIdleClock clock(kIdle);
  clock.Issued(0);
  clock.Connections(1, 10);
  Expect(!clock.RotateAt(), "no rotation is scheduled while a client is connected");
  Expect(!clock.Due(10 * kIdle), "a connected client keeps the token for hours");
  clock.Connections(2, 20);
  clock.Connections(1, 30);
  Expect(!clock.Due(10 * kIdle), "one of two clients leaving keeps the token");
}

void TheIdleTimeCountsFromTheLastDisconnect() {
  ControlTokenIdleClock clock(kIdle);
  clock.Issued(0);
  clock.Connections(1, 10);
  clock.Connections(0, 5000);
  Expect(clock.RotateAt() == std::optional<double>(5000 + kIdle), "the idle time restarts when the last client leaves");
  Expect(!clock.Due(5000 + kIdle - 1), "time spent connected doesn't count toward the idle time");
  Expect(clock.Due(5000 + kIdle), "the idle time after the last disconnect rotates");
}

void ARepeatedZeroCountKeepsTheFirstIdleStart() {
  ControlTokenIdleClock clock(kIdle);
  clock.Issued(0);
  clock.Connections(0, 600);
  Expect(clock.RotateAt() == std::optional<double>(kIdle), "a report of zero clients while idle doesn't push the rotation back");
}

void ANewTokenRestartsTheIdleTime() {
  ControlTokenIdleClock clock(kIdle);
  clock.Issued(0);
  Expect(clock.Due(kIdle), "the first token is due");
  clock.Issued(kIdle);
  Expect(!clock.Due(kIdle + 1), "the new token is not due at once");
  Expect(clock.Due(2 * kIdle), "the new token is due one idle time later");
}

void AStoppedServerSchedulesNothing() {
  ControlTokenIdleClock clock(kIdle);
  clock.Issued(0);
  clock.Connections(1, 1);
  clock.Stopped();
  Expect(!clock.RotateAt(), "a stopped server schedules no rotation");
  Expect(!clock.Due(1e9), "a stopped server is never due");
  clock.Issued(2000);
  Expect(clock.RotateAt() == std::optional<double>(2000 + kIdle), "a restarted server starts with no clients");
}

void AClockThatGoesBackDoesNotRotateEarly() {
  ControlTokenIdleClock clock(kIdle);
  clock.Issued(1000);
  Expect(!clock.Due(10), "an earlier reading is not due");
}

}

int main() {
  NothingRotatesBeforeATokenIsIssued();
  AnIdleTokenRotatesAfterTheIdleTime();
  AConnectedClientHoldsTheToken();
  TheIdleTimeCountsFromTheLastDisconnect();
  ARepeatedZeroCountKeepsTheFirstIdleStart();
  ANewTokenRestartsTheIdleTime();
  AStoppedServerSchedulesNothing();
  AClockThatGoesBackDoesNotRotateEarly();
  if (failures) {
    std::printf("%d failures\n", failures);
    return EXIT_FAILURE;
  }
  std::printf("token idle scenarios passed\n");
  return EXIT_SUCCESS;
}
