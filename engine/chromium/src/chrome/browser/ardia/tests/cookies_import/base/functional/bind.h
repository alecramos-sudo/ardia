#pragma once
#include <functional>
#include <utility>
#include "base/functional/callback.h"
namespace base {
template <typename T>
T* Unretained(T* value) {
  return value;
}
template <typename F, typename... Bound>
auto BindOnce(F function, Bound... bound) {
  return [function, ... bound = std::move(bound)](auto&&... rest) mutable {
    return std::invoke(function, std::move(bound)..., std::forward<decltype(rest)>(rest)...);
  };
}
}
