#ifndef ARDIA_CORE_RENDERER_AC_RENDERER_SCRIPTS_H_
#define ARDIA_CORE_RENDERER_AC_RENDERER_SCRIPTS_H_

#include <cstddef>
#include <iterator>
#include <string>

#include "gin/converter.h"
#include "third_party/blink/public/platform/web_string.h"
#include "third_party/blink/public/platform/web_url.h"
#include "third_party/blink/public/web/web_script_source.h"
#include "url/gurl.h"
#include "v8/include/v8-context.h"
#include "v8/include/v8-exception.h"
#include "v8/include/v8-function.h"
#include "v8/include/v8-isolate.h"
#include "v8/include/v8-local-handle.h"
#include "v8/include/v8-message.h"
#include "v8/include/v8-primitive.h"
#include "v8/include/v8-script.h"

namespace ardiacore {

inline constexpr char kPictureInPictureCandidates[] =
    "const videos = [...document.querySelectorAll('video')].filter((v) => "
    "v.readyState > 0 && v.clientWidth * v.clientHeight > 0);";

inline constexpr char kHasPictureInPictureCandidateScript[] =
    "return videos.length > 0;";

inline constexpr char kPictureInPictureForUserScript[] =
    "videos.sort((a, b) => (b.paused ? 0 : 1) - (a.paused ? 0 : 1) || "
    "b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight);"
    "if (!videos.length) return false;"
    "if (document.pictureInPictureElement === videos[0]) return true;"
    "return videos[0].requestPictureInPicture().then(() => true, () => false);";

inline std::string PictureInPictureScript(const char* body) {
  return std::string("(() => {") + kPictureInPictureCandidates + body + "})()";
}

inline bool FitsUtf8(v8::Isolate* isolate,
                     v8::Local<v8::String> text,
                     size_t limit) {
  return static_cast<size_t>(text->Length()) <= limit &&
         text->Utf8Length(isolate) <= limit;
}

inline blink::WebScriptSource Source(const std::string& code, const char* url) {
  return blink::WebScriptSource(blink::WebString::FromUtf8(code),
                                blink::WebURL(GURL(url)));
}

inline v8::MaybeLocal<v8::Function> CompileEvaluation(
    v8::Isolate* isolate,
    v8::Local<v8::Context> context,
    const std::string& code) {
  v8::TryCatch compile_errors(isolate);
  v8::ScriptCompiler::Source source(
      gin::StringToV8(isolate, "'use strict';\n" + code),
      v8::ScriptOrigin(gin::StringToV8(isolate, "ardia://evaluate")));
  v8::Local<v8::String> parameters[] = {gin::StringToV8(isolate, "post")};
  return v8::ScriptCompiler::CompileFunction(context, &source,
                                             std::size(parameters), parameters);
}

}

#endif
