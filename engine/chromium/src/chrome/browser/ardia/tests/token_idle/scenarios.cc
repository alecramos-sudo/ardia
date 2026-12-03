#include <cstdio>
#include <cstdlib>
#include <optional>
#include <string>

#include "chrome/browser/ardia/ac_cli_token_idle.h"

namespace {

using ardia::ControlTokenLife;

constexpr double kIdle = 900;
constexpr double kGrace = ardia::kRetiringTokenGraceSeconds;

int failures = 0;

void Expect(bool ok, const char* what) {
  if (!ok) {
    std::printf("FAIL %s\n", what);
    ++failures;
  }
}

ControlTokenLife Issued(double at) {
  ControlTokenLife life(kIdle);
  life.Issue("first-token-0123456789", at);
  return life;
}

void NothingRotatesBeforeATokenIsIssued() {
  ControlTokenLife life(kIdle);
  Expect(!life.RotateAt(), "no rotation is scheduled before the first token");
  Expect(!life.Due(1e9), "nothing is due before the first token");
  Expect(!life.Accepts("anything", 0), "no token is accepted before the first one");
}

void AnIdleTokenIsDueAfterTheIdleTime() {
  ControlTokenLife life = Issued(100);
  Expect(life.RotateAt() == std::optional<double>(100 + kIdle), "rotation is scheduled one idle time after issue");
  Expect(!life.Due(100 + kIdle - 0.001), "just under the idle time is not due");
  Expect(life.Due(100 + kIdle), "exactly the idle time is due");
}

void AConnectedClientHoldsTheToken() {
  ControlTokenLife life = Issued(0);
  life.Connections(1, 10);
  Expect(!life.RotateAt(), "no rotation is scheduled while a client is connected");
  Expect(!life.Due(10 * kIdle), "a connected client keeps the token for hours");
  life.Connections(2, 20);
  life.Connections(1, 30);
  Expect(!life.Due(10 * kIdle), "one of two clients leaving keeps the token");
  life.Connections(0, 5000);
  Expect(!life.Due(5000 + kIdle - 1), "time spent connected doesn't count toward the idle time");
  Expect(life.Due(5000 + kIdle), "the idle time after the last disconnect is due");
}

void ARepeatedZeroCountKeepsTheFirstIdleStart() {
  ControlTokenLife life = Issued(0);
  life.Connections(0, 600);
  Expect(life.RotateAt() == std::optional<double>(kIdle), "a report of zero clients while idle doesn't push the rotation back");
}

void TheOldTokenWorksUntilTheNewFileIsWritten() {
  ControlTokenLife life = Issued(0);
  life.Rotate("second-token-0123456789", kIdle);
  Expect(life.Accepts("second-token-0123456789", kIdle), "the new token works at once");
  Expect(life.Accepts("first-token-0123456789", kIdle + 1), "the old token still works while the file is being written");
  Expect(!life.Accepts("first-token-0123456789", kIdle + kGrace + 0.001), "the old token ends after the grace even if the write never answers");
  Expect(!life.Published("first-token-0123456789", true), "a write of an older token changes nothing");
  Expect(life.Accepts("first-token-0123456789", kIdle + 1), "an older write doesn't end the new token's grace");
  Expect(!life.Published("second-token-0123456789", true), "a written file needs no retry");
  Expect(!life.Accepts("first-token-0123456789", kIdle + 1), "the old token ends once the new file is written");
  Expect(life.Accepts("second-token-0123456789", kIdle + 1), "the new token keeps working");
  Expect(!life.Due(2 * kIdle - 1) && life.Due(2 * kIdle), "the new token is due one idle time after it was made");
}

void AFailedWriteEndsTheOldTokenAndRetriesWithBackoff() {
  ControlTokenLife life = Issued(0);
  life.Rotate("second-token-0123456789", kIdle);
  Expect(life.Published("second-token-0123456789", false) == std::optional<double>(1), "the first retry comes after a second");
  Expect(!life.Accepts("first-token-0123456789", kIdle + 1), "a failed write ends the expired file token at once");
  Expect(life.Accepts("second-token-0123456789", kIdle + 1), "the new token still works through the socket");
  Expect(life.Published("second-token-0123456789", false) == std::optional<double>(2), "the second retry waits twice as long");
  double delay = 0;
  for (int i = 0; i < 20; i++) delay = *life.Published("second-token-0123456789", false);
  Expect(delay == ardia::kRepublishMostDelaySeconds, "retries wait at most five minutes");
  Expect(!life.Published("second-token-0123456789", true), "a write that lands needs no retry");
  life.Rotate("third-token-0123456789", 3 * kIdle);
  Expect(life.Published("third-token-0123456789", false) == std::optional<double>(1), "a landed write starts the backoff over");
}

void ASleepPastTheDeadlineGivesTheOldTokenNoGrace() {
  ControlTokenLife life = Issued(0);
  const double woke = kIdle + 8 * 3600;
  Expect(life.Due(woke), "a token is due after an overnight sleep");
  life.Rotate("second-token-0123456789", woke);
  Expect(!life.Accepts("first-token-0123456789", woke), "the expired token isn't accepted after the sleep, even while the file is written");
  Expect(life.Accepts("second-token-0123456789", woke), "the new token works");
}

void AClockThatGoesBackMakesTheTokenDue() {
  ControlTokenLife life = Issued(1000);
  Expect(life.Due(10), "a reading before the token was made rotates it");
  life.Rotate("second-token-0123456789", 10);
  Expect(!life.Accepts("first-token-0123456789", 10), "the old token gets no grace when the clock went back");
}

void AStoppedServerAcceptsAndSchedulesNothing() {
  ControlTokenLife life = Issued(0);
  life.Connections(1, 1);
  life.Clear();
  Expect(!life.RotateAt(), "a stopped server schedules no rotation");
  Expect(!life.Due(1e9), "a stopped server is never due");
  Expect(!life.Accepts("first-token-0123456789", 1), "a stopped server accepts no token");
  Expect(!life.Published("first-token-0123456789", false), "a write that lands after a stop asks for no retry");
  life.Issue("again-token-0123456789", 2000);
  Expect(life.RotateAt() == std::optional<double>(2000 + kIdle), "a restarted server starts with no clients");
}

void TokensMustMatchExactly() {
  ControlTokenLife life = Issued(0);
  Expect(!life.Accepts("", 1), "an empty token is refused");
  Expect(!life.Accepts("first-token-012345678", 1), "a prefix is refused");
  Expect(!life.Accepts("first-token-01234567890", 1), "a longer token is refused");
  Expect(!life.Accepts("first-token-0123456788", 1), "one different character is refused");
}

}

int main() {
  NothingRotatesBeforeATokenIsIssued();
  AnIdleTokenIsDueAfterTheIdleTime();
  AConnectedClientHoldsTheToken();
  ARepeatedZeroCountKeepsTheFirstIdleStart();
  TheOldTokenWorksUntilTheNewFileIsWritten();
  AFailedWriteEndsTheOldTokenAndRetriesWithBackoff();
  ASleepPastTheDeadlineGivesTheOldTokenNoGrace();
  AClockThatGoesBackMakesTheTokenDue();
  AStoppedServerAcceptsAndSchedulesNothing();
  TokensMustMatchExactly();
  if (failures) {
    std::printf("%d failures\n", failures);
    return EXIT_FAILURE;
  }
  std::printf("token idle scenarios passed\n");
  return EXIT_SUCCESS;
}
