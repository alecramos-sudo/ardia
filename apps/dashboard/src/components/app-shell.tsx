import { useIsFetching, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate, useRouterState, useSearch } from "@tanstack/react-router";
import {
  Bug,
  Filter,
  Gauge,
  GitCompareArrows,
  Globe,
  HeartPulse,
  Inbox,
  LayoutGrid,
  LogOut,
  MessageSquareWarning,
  MonitorPlay,
  RefreshCw,
  Search,
  Settings2,
  Terminal,
  TrendingDown,
  UserRound,
  Users,
  X,
} from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type ComponentType, type ReactNode } from "react";
import { GithubMark } from "@/components/github-mark";
import { OrchidKbd, OrchidThemeSwitcher } from "@/components/orchid/primitives";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarTrigger,
  useSidebar,
} from "@/components/ui/sidebar";
import { Skeleton } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { hexclaveClientApp } from "@/lib/hexclave";
import { RANGES, RANGE_LABEL, parseRange, type RangeKey } from "@/lib/range";
import { cn } from "@/lib/utils";
import { forgetViewer } from "@/lib/viewer-cache";

type NavItem = { to: string; label: string; icon: ComponentType<{ className?: string }> };
type NavGroup = { label: string; items: readonly NavItem[] };

const NAV_GROUPS: readonly NavGroup[] = [
  {
    label: "Insights",
    items: [
      { to: "/", label: "Overview", icon: LayoutGrid },
      { to: "/correlations", label: "Correlations", icon: GitCompareArrows },
      { to: "/regressions", label: "Regressions", icon: TrendingDown },
    ],
  },
  {
    label: "Product",
    items: [
      { to: "/users", label: "Users", icon: Users },
      { to: "/people", label: "People", icon: UserRound },
      { to: "/funnels", label: "Funnels", icon: Filter },
      { to: "/performance", label: "Performance", icon: Gauge },
      { to: "/health", label: "Health", icon: HeartPulse },
      { to: "/settings", label: "Settings", icon: Settings2 },
    ],
  },
  {
    label: "Web & Ops",
    items: [
      { to: "/site", label: "Site", icon: Globe },
      { to: "/replays", label: "Replays", icon: MonitorPlay },
      { to: "/errors", label: "Errors", icon: Bug },
      { to: "/feedback", label: "Feedback", icon: MessageSquareWarning },
      { to: "/triage", label: "Triage", icon: Inbox },
      { to: "/github", label: "GitHub", icon: GithubMark },
    ],
  },
  {
    label: "Data",
    items: [{ to: "/explorer", label: "SQL & MCP", icon: Terminal }],
  },
];

const ALL_NAV = NAV_GROUPS.flatMap((g) => g.items.map((item) => ({ ...item, group: g.label })));
const SHORT: Record<RangeKey, string> = { "24h": "24h", "7d": "7d", "30d": "30d", "90d": "90d", all: "All" };

export function RangePicker({ className }: { className?: string }) {
  const range = parseRange(useSearch({ from: "/_app" }).range);
  const navigate = useNavigate();
  return (
    <ToggleGroup
      type="single"
      value={range}
      onValueChange={(value) => {
        if (value) navigate({ to: ".", search: (prev) => ({ ...prev, range: value === "7d" ? undefined : (value as RangeKey) }) });
      }}
      aria-label="Time range"
      className={cn("h-8 rounded-lg bg-surface-subtle p-0.5 shadow-none", className)}
    >
      {RANGES.map((r) => (
        <ToggleGroupItem
          key={r}
          value={r}
          aria-label={RANGE_LABEL[r]}
          className="h-7 cursor-pointer rounded-md px-2.5 font-mono text-[11px] font-medium text-muted-foreground transition-colors duration-150 data-[state=on]:bg-surface data-[state=on]:text-foreground data-[state=on]:shadow-[var(--orchid-shadow-xs)] sm:px-2.5"
        >
          {SHORT[r]}
        </ToggleGroupItem>
      ))}
    </ToggleGroup>
  );
}

function NavLinks() {
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const { setOpenMobile } = useSidebar();
  return (
    <div className="grid gap-4">
      {NAV_GROUPS.map((group) => (
        <SidebarGroup key={group.label} className="p-0">
          <SidebarGroupLabel className="h-6 px-2.5 text-[11px] font-medium text-muted-foreground">{group.label}</SidebarGroupLabel>
          <SidebarGroupContent>
            <SidebarMenu className="gap-0.5">
              {group.items.map((item) => {
                const active = item.to === "/" ? pathname === "/" : pathname.startsWith(item.to);
                return (
                  <SidebarMenuItem key={item.to}>
                    <SidebarMenuButton
                      asChild
                      isActive={active}
                      tooltip={item.label}
                      className={cn(
                        "h-8 gap-2.5 rounded-lg px-2.5 text-[13px] transition-colors duration-150",
                        active ? "bg-surface-subtle font-medium text-foreground" : "text-muted-foreground hover:bg-surface-weak hover:text-foreground",
                      )}
                    >
                      <Link to={item.to} search={(prev) => ({ range: prev.range })} onClick={() => setOpenMobile(false)}>
                        <item.icon className={cn("size-3.5 shrink-0", active ? "text-foreground" : "text-muted-foreground/80")} />
                        <span className="truncate">{item.label}</span>
                      </Link>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                );
              })}
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>
      ))}
    </div>
  );
}

function Brand() {
  return (
    <Link to="/" search={(prev) => ({ range: prev.range })} className="flex items-center gap-2.5 rounded-lg px-2 py-1.5 transition-colors duration-150 hover:bg-surface-weak">
      <img src="/app-icon.png" alt="" className="size-6 rounded-[6px]" width={24} height={24} />
      <span className="text-[14px] font-semibold text-foreground">Ardia</span>
    </Link>
  );
}

function SignOutButton() {
  const queryClient = useQueryClient();
  return (
    <button
      type="button"
      onClick={async () => {
        forgetViewer();
        queryClient.clear();
        await hexclaveClientApp.signOut({ redirectUrl: "/sign-in" });
      }}
      className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground transition-colors duration-150 hover:text-foreground"
    >
      <LogOut className="size-3" />
      Sign out
    </button>
  );
}

function CommandPalette({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [queryText, setQueryText] = useState("");
  const [active, setActive] = useState(0);
  const navigate = useNavigate();
  const range = useSearch({ from: "/_app" }).range;
  const { setOpenMobile } = useSidebar();
  const listId = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) {
      setQueryText("");
      setActive(0);
      return;
    }
    const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const previous = active && !active.closest("[data-mobile='true']") ? active : null;
    setOpenMobile(false);
    inputRef.current?.focus();
    const keepFocus = (event: FocusEvent) => {
      if (event.target instanceof Node && dialogRef.current?.contains(event.target)) return;
      inputRef.current?.focus();
    };
    document.addEventListener("focusin", keepFocus);
    return () => {
      document.removeEventListener("focusin", keepFocus);
      if (previous?.isConnected) previous.focus();
    };
  }, [open, setOpenMobile]);

  const filtered = useMemo(() => {
    const q = queryText.trim().toLowerCase();
    if (!q) return ALL_NAV;
    return ALL_NAV.filter((item) => item.label.toLowerCase().includes(q) || item.group.toLowerCase().includes(q) || item.to.toLowerCase().includes(q));
  }, [queryText]);

  const activeIndex = filtered.length ? Math.min(active, filtered.length - 1) : -1;

  useEffect(() => {
    if (activeIndex < 0) return;
    document.getElementById(`${listId}-${activeIndex}`)?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, listId]);

  if (!open) return null;

  const go = (item: NavItem) => {
    void navigate({ to: item.to, search: range ? { range } : {} });
    onClose();
  };

  return (
    <div className="fixed inset-0 z-50 flex items-start justify-center bg-black/25 px-4 pt-[14vh]" onClick={onClose}>
      <div
        ref={dialogRef}
        className="orchid-composer w-full max-w-md shadow-[var(--orchid-shadow-lg)]"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            onClose();
            return;
          }
          if (e.key === "Tab") {
            e.preventDefault();
            inputRef.current?.focus();
          }
        }}
        role="dialog"
        aria-modal="true"
        aria-label="Quick navigation"
      >
        <div className="orchid-composer-inner overflow-hidden">
          <div className="flex items-center gap-2 border-b border-border px-3 py-2.5">
            <Search className="size-3.5 text-muted-foreground" aria-hidden />
            <input
              ref={inputRef}
              role="combobox"
              aria-expanded="true"
              aria-controls={listId}
              aria-autocomplete="list"
              aria-activedescendant={activeIndex >= 0 ? `${listId}-${activeIndex}` : undefined}
              aria-label="Jump to page"
              value={queryText}
              onChange={(e) => {
                setQueryText(e.target.value);
                setActive(0);
              }}
              onKeyDown={(e) => {
                if (e.key === "ArrowDown" && filtered.length) {
                  e.preventDefault();
                  setActive((activeIndex + 1) % filtered.length);
                } else if (e.key === "ArrowUp" && filtered.length) {
                  e.preventDefault();
                  setActive((activeIndex - 1 + filtered.length) % filtered.length);
                } else if (e.key === "Enter" && activeIndex >= 0) {
                  e.preventDefault();
                  go(filtered[activeIndex]!);
                }
              }}
              placeholder="Jump to page..."
              className="w-full bg-transparent text-sm text-foreground placeholder:text-muted-foreground focus:outline-none"
            />
            <button type="button" tabIndex={-1} onClick={onClose} className="cursor-pointer rounded p-0.5 text-muted-foreground hover:text-foreground" aria-label="Close">
              <X className="size-3.5" />
            </button>
          </div>
          <ul id={listId} role="listbox" aria-label="Pages" className="max-h-72 overflow-y-auto p-1">
            {filtered.map((item, index) => (
              <li
                key={item.to}
                id={`${listId}-${index}`}
                role="option"
                aria-selected={index === activeIndex}
                onMouseEnter={() => setActive(index)}
                onClick={() => go(item)}
                className={cn(
                  "flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-[13px] transition-colors duration-100",
                  index === activeIndex ? "bg-surface-subtle" : "",
                )}
              >
                <item.icon className="size-3.5 text-muted-foreground" />
                <span className="flex-1 text-foreground">{item.label}</span>
                <span className="text-[11px] text-muted-foreground">{item.group}</span>
              </li>
            ))}
          </ul>
          {!filtered.length ? (
            <p role="status" className="px-3 pb-6 pt-5 text-center text-xs text-muted-foreground">
              No matching views
            </p>
          ) : null}
        </div>
      </div>
    </div>
  );
}

export function ShellSkeleton() {
  return (
    <div className="flex min-h-dvh bg-background">
      <div className="hidden w-56 shrink-0 flex-col gap-2 border-r border-border px-3 pt-4 md:flex">
        <div className="mb-3 flex items-center gap-2 px-2">
          <img src="/app-icon.png" alt="" className="size-6 rounded-[6px]" width={24} height={24} />
          <Skeleton className="h-4 w-16" />
        </div>
        {Array.from({ length: 12 }, (_, i) => (
          <Skeleton key={i} className="h-7 rounded-md" />
        ))}
      </div>
      <div className="flex-1">
        <div className="h-12 border-b border-border" />
        <div className="mx-auto grid max-w-[1320px] gap-6 px-4 py-7 sm:px-8">
          <Skeleton className="h-7 w-40" />
          <Skeleton className="h-24 rounded-xl" />
          <Skeleton className="h-64 rounded-xl" />
        </div>
      </div>
    </div>
  );
}

const OTHER_OPEN_DIALOG = '[role="dialog"][data-state="open"]:not([data-mobile="true"])';

export function AppShell({ email, children }: { email: string; children: ReactNode }) {
  const loading = useIsFetching() > 0;
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const [paletteOpen, setPaletteOpen] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (document.querySelector(OTHER_OPEN_DIALOG)) return;
        setPaletteOpen((v) => !v);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const currentNav = ALL_NAV.find((item) => (item.to === "/" ? pathname === "/" : pathname.startsWith(item.to)));

  return (
    <SidebarProvider>
      <Sidebar collapsible="offcanvas" className="border-r border-sidebar-border bg-sidebar">
        <SidebarHeader className="px-2.5 pt-3 pb-1">
          <Brand />
        </SidebarHeader>
        <SidebarContent className="px-2.5 py-3">
          <NavLinks />
        </SidebarContent>
        <SidebarFooter className="border-t border-sidebar-border px-4 py-3">
          <div className="grid gap-1.5">
            <span className="truncate text-xs text-muted-foreground" title={email}>
              {email}
            </span>
            <OrchidThemeSwitcher className="sm:hidden" />
            <SignOutButton />
          </div>
        </SidebarFooter>
      </Sidebar>
      <SidebarInset className="min-w-0 bg-background">
        <header className="sticky top-0 z-20 flex h-12 items-center gap-2.5 border-b border-border bg-background/90 px-4 backdrop-blur-sm sm:px-8">
          <SidebarTrigger className="-ml-1 md:hidden" />
          <div className="flex min-w-0 items-center gap-2 md:hidden">
            <img src="/app-icon.png" alt="" className="size-5 rounded-[5px]" width={20} height={20} />
            <span className="text-sm font-semibold">Ardia</span>
          </div>
          <div className="hidden items-center gap-1.5 text-xs text-muted-foreground md:flex">
            <span>{currentNav?.group ?? "Ardia"}</span>
            <span className="opacity-35">/</span>
            <span className="font-medium text-foreground">{currentNav?.label ?? "Dashboard"}</span>
          </div>
          <div className="ml-auto flex items-center gap-2">
            <button
              type="button"
              onClick={() => setPaletteOpen(true)}
              aria-label="Quick navigation"
              className="hidden h-8 cursor-pointer items-center gap-2 rounded-lg border border-border bg-surface px-2.5 text-xs text-muted-foreground transition-colors duration-150 hover:bg-surface-weak hover:text-foreground sm:inline-flex"
            >
              <Search className="size-3.5" />
              <OrchidKbd>⌘K</OrchidKbd>
            </button>
            <RefreshCw className={cn("size-3.5 text-muted-foreground transition-opacity duration-150", loading ? "animate-spin opacity-100" : "opacity-0")} aria-hidden />
            <RangePicker />
            <OrchidThemeSwitcher className="hidden sm:inline-flex" />
          </div>
        </header>
        <main className="mx-auto grid w-full max-w-[1320px] gap-6 px-4 py-6 sm:px-8 sm:py-8">{children}</main>
      </SidebarInset>
      <CommandPalette open={paletteOpen} onClose={() => setPaletteOpen(false)} />
    </SidebarProvider>
  );
}
