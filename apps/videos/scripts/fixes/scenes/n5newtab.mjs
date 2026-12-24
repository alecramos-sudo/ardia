export default {
  session: "session-0251n5-newtab.json",
  async act(ctx) {
    ctx.mark("go");
    ctx.callout(ctx.side === "after" ? "+ New Tab stays whole" : "+ New Tab blinks out", { tone: ctx.side === "after" ? "good" : "bad", place: "bottom" });
    await ctx.call("new_tab", { window: ctx.window, url: "http://ferry.example/", background: true });
    await ctx.sleep(1500);
  },
};
