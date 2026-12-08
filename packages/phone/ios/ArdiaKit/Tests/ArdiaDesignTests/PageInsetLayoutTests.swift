import ArdiaDesign
import Testing

struct PageInsetLayoutTests {
  @Test func `at rest the scroll view keeps automatic adjustment so WebKit handles keyboard and obscured insets`() {
    let duoSafe = PageEdgeInsets(top: 0, left: 0, bottom: 34, right: 84)
    let plan = PageInsetLayout.plan(
      pinsSafeArea: true,
      inWindow: true,
      isTransformed: false,
      wasPinned: false,
      obscuresSafeTop: false,
      safeAreaTop: 0,
      obscuredTop: 0,
      obscuredBottom: 75,
      topClearance: 0,
      heldSafeArea: duoSafe,
      isInteracting: false,
      isEditing: false,
      isRefreshing: false
    )
    #expect(!plan.activePin)
    #expect(plan.contentInset == .zero)
    #expect(plan.obscuredInsets == PageEdgeInsets(top: 0, left: 0, bottom: 75, right: 0))
    #expect(!plan.preservesOffset)
    #expect(plan.allowsTopAnchorSnap)
  }

  @Test func `during a deck pull transform safe area is pinned and preserves side protection without double-counting right inset`() {
    let landscapeSafe = PageEdgeInsets(top: 0, left: 62, bottom: 21, right: 84)
    let plan = PageInsetLayout.plan(
      pinsSafeArea: true,
      inWindow: true,
      isTransformed: true,
      wasPinned: false,
      obscuresSafeTop: false,
      safeAreaTop: 0,
      obscuredTop: 0,
      obscuredBottom: 75,
      topClearance: 0,
      heldSafeArea: landscapeSafe,
      isInteracting: false,
      isEditing: false,
      isRefreshing: false
    )
    #expect(plan.activePin)
    #expect(plan.obscuredInsets == PageEdgeInsets(top: 0, left: 62, bottom: 75, right: 84))
    #expect(plan.contentInset == PageEdgeInsets(top: 0, left: 62, bottom: 75, right: 0))
    #expect(plan.preservesOffset)
    #expect(!plan.allowsTopAnchorSnap)
  }

  @Test func `editing never switches to pinned manual adjustment even when transformed`() {
    let duoSafe = PageEdgeInsets(top: 0, left: 0, bottom: 34, right: 84)
    let plan = PageInsetLayout.plan(
      pinsSafeArea: true,
      inWindow: true,
      isTransformed: true,
      wasPinned: false,
      obscuresSafeTop: false,
      safeAreaTop: 0,
      obscuredTop: 0,
      obscuredBottom: 75,
      topClearance: 0,
      heldSafeArea: duoSafe,
      isInteracting: false,
      isEditing: true,
      isRefreshing: false
    )
    #expect(!plan.activePin)
    #expect(plan.contentInset == .zero)
    #expect(plan.obscuredInsets == PageEdgeInsets(top: 0, left: 0, bottom: 75, right: 0))
    #expect(!plan.allowsTopAnchorSnap)
  }

  @Test func `releasing a deck pull returns to automatic adjustment while preserving the scroll offset`() {
    let iphoneSafe = PageEdgeInsets(top: 62, left: 0, bottom: 34, right: 0)
    let plan = PageInsetLayout.plan(
      pinsSafeArea: true,
      inWindow: true,
      isTransformed: false,
      wasPinned: true,
      obscuresSafeTop: true,
      safeAreaTop: 62,
      obscuredTop: 0,
      obscuredBottom: 75,
      topClearance: 0,
      heldSafeArea: iphoneSafe,
      isInteracting: false,
      isEditing: false,
      isRefreshing: false
    )
    #expect(!plan.activePin)
    #expect(plan.contentInset == .zero)
    #expect(plan.obscuredInsets == PageEdgeInsets(top: 62, left: 0, bottom: 75, right: 0))
    #expect(plan.preservesOffset)
    #expect(!plan.allowsTopAnchorSnap)
  }

  @Test func `active scrolling, text editing, or refresh never snaps the page back to the top`() {
    let safe = PageEdgeInsets(top: 62, left: 0, bottom: 34, right: 0)
    let scrolling = PageInsetLayout.plan(
      pinsSafeArea: true, inWindow: true, isTransformed: false, wasPinned: false,
      obscuresSafeTop: false, safeAreaTop: 62, obscuredTop: 0, obscuredBottom: 75, topClearance: 0,
      heldSafeArea: safe, isInteracting: true, isEditing: false, isRefreshing: false
    )
    let editing = PageInsetLayout.plan(
      pinsSafeArea: true, inWindow: true, isTransformed: false, wasPinned: false,
      obscuresSafeTop: false, safeAreaTop: 62, obscuredTop: 0, obscuredBottom: 75, topClearance: 0,
      heldSafeArea: safe, isInteracting: false, isEditing: true, isRefreshing: false
    )
    let refreshing = PageInsetLayout.plan(
      pinsSafeArea: true, inWindow: true, isTransformed: false, wasPinned: false,
      obscuresSafeTop: false, safeAreaTop: 62, obscuredTop: 0, obscuredBottom: 75, topClearance: 0,
      heldSafeArea: safe, isInteracting: false, isEditing: false, isRefreshing: true
    )
    #expect(!scrolling.allowsTopAnchorSnap)
    #expect(!editing.allowsTopAnchorSnap)
    #expect(!refreshing.allowsTopAnchorSnap)
  }

  @Test func `split card top clearance applies cleanly without pinning safe area`() {
    let plan = PageInsetLayout.plan(
      pinsSafeArea: false,
      inWindow: true,
      isTransformed: true,
      wasPinned: false,
      obscuresSafeTop: false,
      safeAreaTop: 0,
      obscuredTop: 0,
      obscuredBottom: 0,
      topClearance: 63,
      heldSafeArea: .zero,
      isInteracting: false,
      isEditing: false,
      isRefreshing: false
    )
    #expect(!plan.activePin)
    #expect(plan.contentInset == PageEdgeInsets(top: 63, left: 0, bottom: 0, right: 0))
    #expect(plan.obscuredInsets == PageEdgeInsets(top: 63, left: 0, bottom: 0, right: 0))
  }

  @Test func `attaching under a transformed pull without a resting safe-area measurement keeps automatic adjustment`() {
    let plan = PageInsetLayout.plan(
      pinsSafeArea: true,
      inWindow: true,
      isTransformed: true,
      wasPinned: false,
      obscuresSafeTop: true,
      safeAreaTop: 59,
      obscuredTop: 0,
      obscuredBottom: 75,
      topClearance: 0,
      heldSafeArea: nil,
      isInteracting: false,
      isEditing: false,
      isRefreshing: false
    )
    #expect(!plan.activePin)
    #expect(plan.contentInset == .zero)
    #expect(plan.obscuredInsets == PageEdgeInsets(top: 59, left: 0, bottom: 75, right: 0))
  }
}
