const DAY = 86_400_000;

export type WeekDay = { day: number; dau: number; weekly: number };

export type WeeklyStickiness = { weekStart: number; averageDau: number; wau: number; value: number };

export function lastWeekStickiness(byDay: readonly WeekDay[], currentWeekStart: number): WeeklyStickiness | null {
  const weekStart = currentWeekStart - 7 * DAY;
  const days = byDay.filter((d) => d.day >= weekStart && d.day < currentWeekStart);
  if (days.length < 7 || days.some((d) => d.dau <= 0)) return null;
  const wau = days.reduce((s, d) => s + d.weekly, 0);
  if (wau <= 0) return null;
  const averageDau = days.reduce((s, d) => s + d.dau, 0) / days.length;
  return { weekStart, averageDau, wau, value: Math.min(1, averageDau / wau) };
}
