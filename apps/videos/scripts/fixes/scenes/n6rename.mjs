export const ROW_X = 200;
export const ROW_EDGE_Y = 229;
export const HALF_GAP = 7;

const press = (ctx, y, clicks) =>
  ctx.input([
    { type: "down", x: ROW_X, y, clicks, native: true },
    { type: "up", x: ROW_X, y, clicks, native: true },
  ]);

export default {
  session: "session-0251n6-rename.json",
  async setup(ctx) {
    await ctx.move(ROW_X, ROW_EDGE_Y + 160);
  },
  async act(ctx) {
    ctx.mark("go");
    await ctx.sleep(500);
    await ctx.glide(ROW_X, ROW_EDGE_Y - HALF_GAP, 600);
    await ctx.sleep(250);
    ctx.mark("click, click");
    await press(ctx, ROW_EDGE_Y - HALF_GAP, 1);
    await ctx.sleep(140);
    await ctx.move(ROW_X, ROW_EDGE_Y + HALF_GAP);
    await press(ctx, ROW_EDGE_Y + HALF_GAP, 2);
    await ctx.sleep(700);
    ctx.callout(ctx.side === "after" ? "Two tabs clicked: no rename" : "Rename opens on the second tab", { tone: ctx.side === "after" ? "good" : "bad", place: "bottom" });
    await ctx.sleep(2200);
    await ctx.key("escape");
    ctx.endCallout();
    await ctx.glide(ROW_X, ROW_EDGE_Y + 160, 500);
  },
};
