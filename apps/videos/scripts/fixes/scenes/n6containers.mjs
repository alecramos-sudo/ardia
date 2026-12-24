export default {
  session: "session-0251n6-containers.json",
  async act(ctx) {
    ctx.mark("go");
    await ctx.sleep(600);
    ctx.callout(ctx.side === "after" ? "Each container tints its tabs" : "No containers: every tab shares one cookie jar", { tone: ctx.side === "after" ? "good" : "bad", place: "bottom" });
    await ctx.sleep(4200);
    ctx.endCallout();
  },
};
