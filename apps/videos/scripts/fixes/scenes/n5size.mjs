const POINTS = { default: 13, large: 15, larger: 17 };
const STEPS = ["default", 14, "large", 16, "larger", 18, 19, 20];

export default {
  session: "session-0251n5-size.json",
  async act(ctx) {
    ctx.mark("go");
    for (const size of STEPS) {
      const taken = await ctx.call("settings.set", { values: { sidebarTextSize: size } }).then(() => true, () => false);
      const now = (await ctx.call("settings.get", { keys: ["sidebarTextSize"] })).sidebarTextSize;
      ctx.endCallout();
      ctx.callout(taken ? `Sidebar text ${POINTS[now] ?? now} pt` : `No ${POINTS[size] ?? size} pt · stays ${POINTS[now] ?? now} pt`, { tone: taken ? "good" : "bad", place: "bottom" });
      await ctx.sleep(900);
    }
    await ctx.sleep(600);
    ctx.endCallout();
  },
};
