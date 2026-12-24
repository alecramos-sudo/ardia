export default {
  session: "session-0251n5-switch.json",
  async setup(ctx) {
    for (const tab of ["t2", "t3", "t4", "t5", "t1"]) {
      await ctx.call("activate_tab", { tab });
      await ctx.sleep(1200);
    }
    await ctx.call("splits.create", { tabs: ["t2", "t3"] });
    await ctx.sleep(1500);
    await ctx.call("activate_tab", { tab: "t4" });
    await ctx.sleep(1200);
    await ctx.call("activate_tab", { tab: "t1" });
    await ctx.sleep(1500);
  },
  async act(ctx) {
    ctx.mark("go");
    await ctx.sleep(400);
    ctx.mark("⌃Tab");
    for (let press = 0; press < 3; press++) {
      await ctx.input([{ type: "keydown", key: "ctrl-tab", native: true }]);
      await ctx.sleep(650);
    }
    await ctx.sleep(2600);
    await ctx.input([{ type: "keyup", key: "ctrl-tab", native: true }]);
    await ctx.sleep(1200);
  },
};
