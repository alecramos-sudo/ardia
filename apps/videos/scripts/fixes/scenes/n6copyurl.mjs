export default {
  session: "session-0251n6-copyurl.json",
  async act(ctx) {
    ctx.mark("go");
    await ctx.sleep(500);
    await ctx.key("cmd-l", "⌘L");
    await ctx.sleep(900);
    await ctx.key("cmd-c", "⌘C");
    await ctx.sleep(600);
    await ctx.key("escape");
    await ctx.sleep(300);
    ctx.callout(ctx.side === "after" ? "⌘C points at ⇧⌘C, the clean copy" : "⌘C copies, and that's all", { tone: ctx.side === "after" ? "good" : "bad", place: "bottom" });
    await ctx.sleep(3000);
    ctx.endCallout();
  },
};
