import { useCallback, useEffect, useRef, useState } from "react";

export function useCopyToClipboard(resetMs = 1600) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const copy = useCallback(
    (text: string) => {
      const clipboard = typeof navigator === "undefined" ? undefined : navigator.clipboard;
      if (!clipboard) {
        setCopied(false);
        return;
      }
      clipboard.writeText(text).then(
        () => {
          window.clearTimeout(timer.current);
          setCopied(true);
          timer.current = window.setTimeout(() => setCopied(false), resetMs);
        },
        () => setCopied(false),
      );
    },
    [resetMs],
  );
  return { copied, copy };
}
