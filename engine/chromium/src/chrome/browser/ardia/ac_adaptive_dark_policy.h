// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_ADAPTIVE_DARK_POLICY_H_
#define CHROME_BROWSER_ARDIA_AC_ADAPTIVE_DARK_POLICY_H_

#include <cstddef>
#include <functional>
#include <map>
#include <string>
#include <string_view>

namespace ardia::adaptive_dark {

inline constexpr size_t kMaxSites = 4096;
inline constexpr size_t kMaxHostBytes = 253;

struct Policy {
  bool dark = false;
  bool everywhere = false;
  std::map<std::string, bool, std::less<>> sites;
};

inline bool CoversScheme(std::string_view scheme) {
  return scheme == "http" || scheme == "https" || scheme == "file";
}

inline bool TakesSite(const Policy& policy, std::string_view host) {
  return !host.empty() && host.size() <= kMaxHostBytes &&
         policy.sites.size() < kMaxSites;
}

inline bool Adapts(const Policy& policy,
                   std::string_view scheme,
                   std::string_view host) {
  if (!policy.dark || !CoversScheme(scheme)) {
    return false;
  }
  const auto site = policy.sites.find(host);
  return site == policy.sites.end() ? policy.everywhere : site->second;
}

}

#endif
