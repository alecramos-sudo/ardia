// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_adaptive_dark_policy.h"

#include <string>
#include <vector>

#include "base/no_destructor.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/web_contents.h"
#include "third_party/blink/public/common/web_preferences/web_preferences.h"
#include "url/gurl.h"

extern bool (*g_ardia_adaptive_dark_web_content)(content::WebContents* contents);

namespace ardia {
namespace {

adaptive_dark::Policy& CurrentPolicy() {
  static base::NoDestructor<adaptive_dark::Policy> policy;
  return *policy;
}

const GURL& PageUrl(content::WebContents* contents) {
  const GURL& committed = contents->GetLastCommittedURL();
  return committed.is_valid() ? committed : contents->GetVisibleURL();
}

bool AdaptsWebContents(content::WebContents* contents) {
  if (!contents) {
    return false;
  }
  const GURL& url = PageUrl(contents);
  return adaptive_dark::Adapts(CurrentPolicy(), url.scheme(), url.host());
}

adaptive_dark::Policy PolicyFrom(const base::DictValue& args) {
  adaptive_dark::Policy policy;
  policy.dark = args.FindBool("dark").value_or(false);
  policy.everywhere = args.FindBool("everywhere").value_or(false);
  const base::DictValue* sites = args.FindDict("sites");
  if (!sites) {
    return policy;
  }
  for (const auto [host, value] : *sites) {
    if (value.is_bool() && adaptive_dark::TakesSite(policy, host)) {
      policy.sites.emplace(host, value.GetBool());
    }
  }
  return policy;
}

std::vector<content::WebContents*> TabContents() {
  std::vector<content::WebContents*> found;
  GlobalBrowserCollection::GetInstance()->ForEach(
      [&](BrowserWindowInterface* browser) {
        TabStripModel* model = browser->GetTabStripModel();
        for (int i = 0; model && i < model->count(); ++i) {
          if (content::WebContents* contents = model->GetWebContentsAt(i)) {
            found.push_back(contents);
          }
        }
        return true;
      });
  return found;
}

}
}

AC_ARGS_CALL(ac_adaptive_dark_set) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  ardia::Reply out = call.TakeReply();
  ardia::CurrentPolicy() = ardia::PolicyFrom(call.args());
  g_ardia_adaptive_dark_web_content = &ardia::AdaptsWebContents;
  int adapted = 0;
  int changed = 0;
  for (content::WebContents* contents : ardia::TabContents()) {
    const bool adapts = ardia::AdaptsWebContents(contents);
    adapted += adapts ? 1 : 0;
    if (contents->GetOrCreateWebPreferences().force_dark_mode_enabled !=
        adapts) {
      contents->OnWebPreferencesChanged();
      ++changed;
    }
  }
  out.Send(base::DictValue()
               .Set("adapted", adapted)
               .Set("changed", changed)
               .Set("sites", static_cast<int>(
                                 ardia::CurrentPolicy().sites.size())));
}
