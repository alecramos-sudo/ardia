#include <cstdio>
#include <cstdlib>
#include <limits>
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
  life.Issue("first-token-0123456789");
  life.StartClock(at);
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
  Expect(!life.Due(4000), "a connected client keeps the token past the idle time");
  life.Connections(2, 4100);
  life.Connections(1, 4200);
  Expect(!life.Due(4500), "one of two clients leaving keeps the token");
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
  Expect(!life.Published("first-token-0123456789", true), "a write of an older token changes nothing");
  Expect(life.Accepts("first-token-0123456789", kIdle + 1), "an older write doesn't end the new token's grace");
  Expect(!life.Published("second-token-0123456789", true), "a written file needs no retry");
  Expect(!life.Accepts("first-token-0123456789", kIdle + 1), "the old token ends once the new file is written");
  Expect(life.Accepts("second-token-0123456789", kIdle + 1), "the new token keeps working");
  Expect(!life.Due(2 * kIdle - 1) && life.Due(2 * kIdle), "the new token is due one idle time after it was made");
  ControlTokenLife unanswered = Issued(0);
  unanswered.Rotate("second-token-0123456789", kIdle);
  Expect(!unanswered.Accepts("first-token-0123456789", kIdle + kGrace + 0.001), "the old token ends after the grace even if the write never answers");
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

void ASmallBackwardCorrectionDoesNotExtendTheToken() {
  ControlTokenLife life = Issued(0);
  Expect(life.Due(kIdle + 5), "the token is due");
  Expect(life.Due(kIdle - 30), "a clock read 35 s earlier afterwards still finds it due");
  Expect(!life.Accepts("nothing-like-it-0123456", kIdle - 30), "nothing else is accepted");
  ControlTokenLife early = Issued(0);
  Expect(!early.Due(kIdle - 1), "not due just before the deadline");
  Expect(!early.Due(kIdle - 60), "a correction backwards keeps it not due");
  Expect(early.Due(kIdle), "and it is due at the deadline, not 60 s later");
}

void AnEndedOldTokenNeverComesBack() {
  ControlTokenLife life = Issued(0);
  life.Rotate("second-token-0123456789", kIdle);
  Expect(life.Accepts("first-token-0123456789", kIdle + 5), "the old token works during its grace");
  Expect(!life.Accepts("first-token-0123456789", kIdle + kGrace + 1), "the old token ends after its grace");
  Expect(!life.Accepts("first-token-0123456789", kIdle + 5), "a clock moved back into the grace doesn't revive it");
  Expect(life.Accepts("second-token-0123456789", kIdle + 5), "the new token keeps working");
}

void TheClockStartsWhenTheFirstFileIsWritten() {
  ControlTokenLife life(kIdle);
  life.Issue("first-token-0123456789");
  Expect(!life.RotateAt(), "no rotation is scheduled before the first file is written");
  Expect(!life.Due(10 * kIdle), "a first write slower than the idle time doesn't make the token due");
  Expect(life.Accepts("first-token-0123456789", 10 * kIdle), "the token being published is accepted");
  life.StartClock(10 * kIdle);
  Expect(!life.Due(11 * kIdle - 1) && life.Due(11 * kIdle), "the idle time counts from the first written file");
  life.StartClock(10.5 * kIdle);
  Expect(life.Due(11 * kIdle), "a later write doesn't restart the clock");
}

void AStoppedServerAcceptsAndSchedulesNothing() {
  ControlTokenLife life = Issued(0);
  life.Connections(1, 1);
  life.Clear();
  Expect(!life.RotateAt(), "a stopped server schedules no rotation");
  Expect(!life.Due(1500), "a stopped server is never due");
  Expect(!life.Accepts("first-token-0123456789", 1), "a stopped server accepts no token");
  Expect(!life.Published("first-token-0123456789", false), "a write that lands after a stop asks for no retry");
  life.Issue("again-token-0123456789");
  life.StartClock(2000);
  Expect(life.RotateAt() == std::optional<double>(2000 + kIdle), "a restarted server starts with no clients");
}

void AFailedClockReadRefusesAndNeverMovesTheClock() {
  ControlTokenLife life = Issued(0);
  Expect(!life.Accepts("first-token-0123456789", std::nullopt), "no reading: the file token is refused");
  Expect(!life.Due(std::nullopt), "no reading: nothing is decided due");
  Expect(life.Accepts("first-token-0123456789", 10), "the next good reading accepts it again");
  life.Connections(1, std::nullopt);
  life.Connections(0, std::nullopt);
  Expect(life.RotateAt() == std::optional<double>(10 + kIdle), "a disconnect read without a clock counts from the last good reading");
  Expect(!life.Due(kIdle), "a failed read doesn't push the latch: still not due at the old deadline");
  Expect(life.Due(10 + kIdle), "due one idle time after the last good reading");
  ControlTokenLife nan = Issued(0);
  Expect(!nan.Accepts("first-token-0123456789", std::numeric_limits<double>::quiet_NaN()), "a NaN reading is refused");
  Expect(!nan.Accepts("first-token-0123456789", std::numeric_limits<double>::infinity()), "an infinite reading is refused");
  Expect(nan.Accepts("first-token-0123456789", 5) && !nan.Due(kIdle - 1), "and neither moved the clock");
  ControlTokenLife unstarted(kIdle);
  unstarted.Issue("first-token-0123456789");
  unstarted.StartClock(std::nullopt);
  Expect(unstarted.RotateAt() == std::optional<double>(kIdle), "a first write without a reading starts the clock at the last good reading, never later");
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
  ASmallBackwardCorrectionDoesNotExtendTheToken();
  AnEndedOldTokenNeverComesBack();
  TheClockStartsWhenTheFirstFileIsWritten();
  AStoppedServerAcceptsAndSchedulesNothing();
  AFailedClockReadRefusesAndNeverMovesTheClock();
  TokensMustMatchExactly();
  if (failures) {
    std::printf("%d failures\n", failures);
    return EXIT_FAILURE;
  }
  std::printf("token idle scenarios passed\n");
  return EXIT_SUCCESS;
}
