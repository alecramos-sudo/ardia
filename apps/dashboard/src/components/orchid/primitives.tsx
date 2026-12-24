import { Monitor, Moon, Sun } from "lucide-react";
import { useRef, type ButtonHTMLAttributes, type KeyboardEvent, type ReactNode } from "react";
import { useTheme, type ThemeChoice } from "@/lib/theme";
import { cn } from "@/lib/utils";

export function SurfaceTray({
  children,
  footer,
  className,
  innerClassName,
}: {
  children: ReactNode;
  footer?: ReactNode;
  className?: string;
  innerClassName?: string;
}) {
  return (
    <div className={cn("orchid-composer flex flex-col", className)}>
      <div className={cn("orchid-composer-inner flex-1", innerClassName)}>{children}</div>
      {footer ? <div className="flex flex-wrap items-center justify-between gap-2 px-3 py-1.5 text-xs text-muted-foreground">{footer}</div> : null}
    </div>
  );
}

type ButtonTone = "primary" | "solid" | "ghost";
type ButtonSize = "xs" | "sm" | "md";

const BTN_SIZE: Record<ButtonSize, string> = {
  xs: "h-6 rounded-md px-2 text-[11px] gap-1",
  sm: "h-7 rounded-md px-2.5 text-xs gap-1.5",
  md: "h-8 rounded-lg px-3 text-[13px] gap-1.5",
};

const BTN_TONE: Record<ButtonTone, string> = {
  primary: "border border-border bg-surface text-foreground shadow-[var(--orchid-shadow-xs)] hover:bg-surface-weak font-medium",
  solid: "bg-foreground text-background border border-transparent hover:opacity-90 font-medium",
  ghost: "bg-transparent border border-transparent text-muted-foreground hover:bg-surface-subtle hover:text-foreground",
};

export function OrchidButton({
  tone = "primary",
  size = "sm",
  className,
  type = "button",
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { tone?: ButtonTone; size?: ButtonSize }) {
  return (
    <button
      type={type}
      className={cn(
        "inline-flex shrink-0 cursor-pointer items-center justify-center whitespace-nowrap transition-[transform,background-color,color,border-color,opacity] duration-150 ease-out select-none active:scale-[0.98] disabled:pointer-events-none disabled:opacity-45",
        BTN_SIZE[size],
        BTN_TONE[tone],
        className,
      )}
      {...props}
    />
  );
}

export function OrchidKbd({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <kbd
      className={cn(
        "inline-flex h-[18px] min-w-[18px] items-center justify-center rounded border border-border bg-surface px-1 font-mono text-[10px] font-medium text-muted-foreground",
        className,
      )}
    >
      {children}
    </kbd>
  );
}

const THEME_OPTIONS: { id: ThemeChoice; label: string; icon: typeof Sun }[] = [
  { id: "system", label: "System theme", icon: Monitor },
  { id: "light", label: "Light theme", icon: Sun },
  { id: "dark", label: "Dark theme", icon: Moon },
];

export function OrchidThemeSwitcher({ className }: { className?: string }) {
  const { theme, setTheme } = useTheme();
  const idx = THEME_OPTIONS.findIndex((o) => o.id === theme);
  return (
    <div className={cn("inline-flex h-8 items-center rounded-lg bg-surface-subtle p-0.5", className)} role="group" aria-label="Color theme">
      <div className="relative grid grid-cols-3">
        <div
          className="pointer-events-none absolute top-0 left-0 size-7 rounded-md bg-surface shadow-[var(--orchid-shadow-xs)] transition-transform duration-150 ease-out"
          style={{ transform: `translateX(${Math.max(0, idx) * 100}%)` }}
        />
        {THEME_OPTIONS.map((opt) => {
          const Icon = opt.icon;
          const active = theme === opt.id;
          return (
            <button
              key={opt.id}
              type="button"
              aria-label={opt.label}
              aria-pressed={active}
              onClick={() => setTheme(opt.id)}
              className={cn(
                "relative z-10 grid size-7 cursor-pointer place-items-center rounded-md transition-colors duration-150",
                active ? "text-foreground" : "text-muted-foreground hover:text-foreground",
              )}
            >
              <Icon className="size-3.5" />
            </button>
          );
        })}
      </div>
    </div>
  );
}

export function OrchidSegmentTabs<T extends string>({
  value,
  onChange,
  items,
  ariaLabel,
  idPrefix,
  className,
}: {
  value: T;
  onChange: (next: T) => void;
  items: readonly { id: T; label: string; badge?: string | number }[];
  ariaLabel: string;
  idPrefix?: string;
  className?: string;
}) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const move = (idx: number) => {
    const next = items[idx];
    if (!next) return;
    onChange(next.id);
    refs.current[idx]?.focus();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>, idx: number) => {
    if (!items.length) return;
    if (e.key === "ArrowRight") {
      e.preventDefault();
      move((idx + 1) % items.length);
    } else if (e.key === "ArrowLeft") {
      e.preventDefault();
      move((idx - 1 + items.length) % items.length);
    } else if (e.key === "Home") {
      e.preventDefault();
      move(0);
    } else if (e.key === "End") {
      e.preventDefault();
      move(items.length - 1);
    }
  };
  return (
    <div role="tablist" aria-label={ariaLabel} className={cn("inline-flex flex-wrap items-center gap-0.5 rounded-lg bg-surface-subtle p-0.5", className)}>
      {items.map((item, idx) => {
        const active = item.id === value;
        return (
          <button
            key={item.id}
            ref={(el) => {
              refs.current[idx] = el;
            }}
            id={idPrefix ? `${idPrefix}-tab-${item.id}` : undefined}
            type="button"
            role="tab"
            tabIndex={active ? 0 : -1}
            aria-selected={active}
            aria-controls={active && idPrefix ? `${idPrefix}-panel-${item.id}` : undefined}
            onClick={() => onChange(item.id)}
            onKeyDown={(e) => onKeyDown(e, idx)}
            className={cn(
              "inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors duration-150",
              active ? "bg-surface text-foreground shadow-[var(--orchid-shadow-xs)]" : "text-muted-foreground hover:text-foreground",
            )}
          >
            <span>{item.label}</span>
            {item.badge !== undefined ? <span className="text-[11px] text-muted-foreground tnum">{item.badge}</span> : null}
          </button>
        );
      })}
    </div>
  );
}
