#pragma once
#include "base/functional/callback.h"
namespace base {
using OnceClosure = OnceCallback<void()>;
}
