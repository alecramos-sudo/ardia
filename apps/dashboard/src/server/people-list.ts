export type PersonCore = unknown[];
export type PersonDetail = unknown[];

export function mergePersonRows(core: readonly PersonCore[], details: readonly PersonDetail[]): unknown[][] {
  const byId = new Map<string, PersonDetail>();
  for (const row of details) byId.set(String(row[0]), row);
  return core.map((row) => {
    const detail = byId.get(String(row[0]));
    const version = String(row[3] ?? "");
    const versionAt = Number(row[8] ?? 0);
    const explicitChannel = String(detail?.[7] ?? "");
    const channelAt = Number(detail?.[8] ?? 0);
    const useExplicit = Boolean(explicitChannel) && (versionAt === 0 || channelAt >= versionAt);
    const channel = version ? (useExplicit ? explicitChannel : version.includes("-nightly") ? "nightly" : "stable") : "";
    return [
      row[0],
      row[1],
      row[2],
      version,
      detail?.[1] ?? "",
      channel,
      detail?.[2] ?? "",
      detail?.[3] ?? "",
      detail?.[4] ?? 0,
      row[4],
      row[5],
      row[6],
      row[7],
      detail?.[5] ?? "",
      detail?.[6] ?? "",
    ];
  });
}
