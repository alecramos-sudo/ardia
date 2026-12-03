// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_unpacked_installs.h"

#include "base/functional/bind.h"
#include "base/memory/weak_ptr.h"
#include "chrome/browser/ardia/ac_engine.h"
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

class UnpackedInstallsState : public ProfileState {
 public:
  explicit UnpackedInstallsState(Profile* profile) : ProfileState(profile) {}

  base::ScopedClosureRunner Begin() {
    if (mode_.Begin(profile()->GetPrefs()->GetBoolean(
            prefs::kExtensionsUIDeveloperMode))) {
      extensions::util::SetDeveloperModeForProfile(profile(), true);
    }
    return base::ScopedClosureRunner(base::BindOnce(
        &UnpackedInstallsState::Settle, weak_factory_.GetWeakPtr()));
  }

 private:
  void Settle() {
    if (mode_.Settle(HasUnpackedExtension(profile()))) {
      extensions::util::SetDeveloperModeForProfile(profile(), false);
    }
  }

  void Release() override {
    weak_factory_.InvalidateWeakPtrs();
    if (mode_.Abandon(HasUnpackedExtension(profile()))) {
      extensions::util::SetDeveloperModeForProfile(profile(), false);
    }
  }

  UnpackedInstallsDeveloperMode mode_;
  base::WeakPtrFactory<UnpackedInstallsState> weak_factory_{this};
};

}

base::ScopedClosureRunner BeginUnpackedInstall(Profile* profile) {
  return StateFor<UnpackedInstallsState>(profile).Begin();
}

}
