export const DONE_BUTTON = [1428, 168];

export default {
  session: "session-0251n6-handoff.json",
  env: { ARDIA_TEST: "controlHandoff=shown" },
  async setup(ctx) {
    await ctx.move(900, 600);
  },
  async act(ctx) {
    ctx.mark("go");
    await ctx.sleep(500);
    const handed = ctx
      .call("tabs.handoff", { tab: "t2", reason: "Solve the CAPTCHA to keep going.", doneHint: "Press Done once the thread loads.", seconds: 12, focus: false }, 20000)
      .then((reply) => ({ ok: true, reply }), (error) => ({ ok: false, error }));
    const early = await Promise.race([handed, ctx.sleep(1200).then(() => null)]);
    if (early && !early.ok) {
      ctx.callout("No way to hand a tab to you", { tone: "bad", place: "bottom" });
      await ctx.sleep(3000);
      ctx.endCallout();
      return;
    }
    ctx.callout("Your turn: Done or Cancel", { tone: "good", place: "bottom" });
    await ctx.sleep(1800);
    await ctx.glide(DONE_BUTTON[0], DONE_BUTTON[1], 700);
    await ctx.sleep(300);
    await ctx.click(DONE_BUTTON[0], DONE_BUTTON[1]);
    const answer = await handed;
    ctx.endCallout();
    ctx.callout(answer.ok ? `Handed back: ${answer.reply?.outcome ?? "done"}` : "No answer", { tone: answer.ok ? "good" : "bad", place: "bottom" });
    await ctx.sleep(1600);
    ctx.endCallout();
  },
};
