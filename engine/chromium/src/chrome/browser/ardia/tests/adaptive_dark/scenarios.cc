#include <cstdio>
#include <cstdlib>
#include <string>

#include "chrome/browser/ardia/ac_adaptive_dark_policy.h"

namespace {

int failures = 0;

void Expect(bool condition, const char* what) {
  if (!condition) {
    std::printf("FAILED: %s\n", what);
    ++failures;
  }
}

}

int main() {
  using ardia::adaptive_dark::Adapts;
  using ardia::adaptive_dark::Policy;
  using ardia::adaptive_dark::TakesSite;

  Policy light;
  light.everywhere = true;
  Expect(!Adapts(light, "https", "example.com"), "nothing adapts while Ardia is light");

  Policy dark;
  dark.dark = true;
  Expect(!Adapts(dark, "https", "example.com"), "the default is off");

  dark.everywhere = true;
  Expect(Adapts(dark, "https", "example.com"), "on everywhere adapts web pages");
  Expect(Adapts(dark, "http", "example.com"), "plain http adapts too");
  Expect(Adapts(dark, "file", ""), "local files adapt");
  Expect(!Adapts(dark, "chrome", "settings"), "browser pages keep their own look");
  Expect(!Adapts(dark, "chrome-extension", "abc"), "extension pages keep their own look");
  Expect(!Adapts(dark, "about", ""), "about:blank is never darkened");
  Expect(!Adapts(dark, "devtools", "devtools"), "DevTools is never darkened");

  dark.sites.emplace("off.example", false);
  dark.sites.emplace("on.example", true);
  Expect(!Adapts(dark, "https", "off.example"), "a site turned off stays off");
  Expect(Adapts(dark, "https", "on.example"), "a site turned on stays on");
  Expect(Adapts(dark, "https", "sub.off.example"), "a choice is for its exact host");

  dark.everywhere = false;
  Expect(Adapts(dark, "https", "on.example"), "a site turned on adapts with the default off");
  Expect(!Adapts(dark, "https", "other.example"), "other sites follow the default");

  dark.dark = false;
  Expect(!Adapts(dark, "https", "on.example"), "a site turned on waits for dark mode");

  Policy capped;
  Expect(!TakesSite(capped, ""), "an empty host is refused");
  Expect(!TakesSite(capped, std::string(254, 'a')), "an overlong host is refused");
  Expect(TakesSite(capped, "example.com"), "a normal host is taken");
  for (size_t i = 0; i < ardia::adaptive_dark::kMaxSites; ++i) {
    capped.sites.emplace("site" + std::to_string(i) + ".example", true);
  }
  Expect(!TakesSite(capped, "one-more.example"), "the site list is capped");

  if (failures) {
    return EXIT_FAILURE;
  }
  std::printf("adaptive dark scenarios passed\n");
  return EXIT_SUCCESS;
}
