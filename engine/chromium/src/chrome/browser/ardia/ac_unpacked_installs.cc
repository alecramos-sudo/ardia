// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_unpacked_installs.h"

#include <map>

#include "base/functional/bind.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "chrome/browser/ardia/ac_unpacked_developer_mode.h"
#include "chrome/browser/extensions/extension_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/common/pref_names.h"
#include "components/prefs/pref_service.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/common/extension.h"
#include "extensions/common/manifest.h"

namespace ardia {
namespace {

std::map<const void*, UnpackedInstallsDeveloperMode>& UnpackedInstalls() {
  static base::NoDestructor<
      std::map<const void*, UnpackedInstallsDeveloperMode>>
      installs;
  return *installs;
}

bool HasUnpackedExtension(Profile* profile) {
  const extensions::ExtensionSet installed =
      extensions::ExtensionRegistry::Get(profile)
          ->GenerateInstalledExtensionsSet();
  for (const auto& extension : installed) {
    if (extensions::Manifest::IsUnpackedLocation(extension->location())) {
      return true;
    }
  }
  return false;
}

void SettleUnpackedInstall(const void* key, base::WeakPtr<Profile> profile) {
  auto it = UnpackedInstalls().find(key);
  if (it == UnpackedInstalls().end()) {
    return;
  }
  const bool turn_off =
      it->second.Settle(profile && HasUnpackedExtension(profile.get()));
  if (it->second.idle()) {
    UnpackedInstalls().erase(it);
  }
  if (turn_off && profile) {
    extensions::util::SetDeveloperModeForProfile(profile.get(), false);
  }
}

}

base::ScopedClosureRunner BeginUnpackedInstall(Profile* profile) {
  const void* key = profile;
  if (UnpackedInstalls()[key].Begin(profile->GetPrefs()->GetBoolean(
          prefs::kExtensionsUIDeveloperMode))) {
    extensions::util::SetDeveloperModeForProfile(profile, true);
  }
  return base::ScopedClosureRunner(
      base::BindOnce(&SettleUnpackedInstall, key, profile->GetWeakPtr()));
}

}
