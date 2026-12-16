# Motion under a finger

koan-kit moves things as iOS does, on every platform, so that a scroll, a swipe back, a sheet pulled down and a row swiped feel like one platform in every app built on the kit. This page is where its numbers come from; `koan_kit::components::physics` is where they live, and what uses them:

| What | Where | Model |
|---|---|---|
| Momentum after a fling | GPUI's touch scrolling; `physics::Decay` | velocity × 0.998 a millisecond (`Decay::NORMAL`), 0.99 for snapped content (`Decay::FAST`) |
| Where a release would rest | `Decay::project` | −v / (1000 · ln rate): half the release speed's worth of a second |
| Content pulled past an end | `Elastic` (a page), `Giving` (a list in a sheet or panel), `physics::rubber_band` | (1 − 1 / (x · 0.55 / d + 1)) · d |
| A release's speed | `Speed` | the last four places the finger was, the moves between them weighted 0.6, 0.35, 0.05 oldest first; nothing once it stood still for 40 ms |
| A page pushed, popped, swiped back | `Push`, `PageStack` | `Spring::PUSH`: critically damped, response 0.344 s, settled in half a second, started at the finger's speed and never passing its place |
| Whether a release goes on | `physics::commits` | where its momentum would carry it is past half way, and it was not flung back |
| Snapping and paging | `physics::snap`, `physics::page` | the stop nearest the projected end; a flick moves one page |
| Springs by name | `Spring::new(response, bounce)` | stiffness (2π / response)², damping 4π · (1 − bounce) / response, as SwiftUI names them; `SMOOTH`, `SNAPPY`, `BOUNCY`, `INTERACTIVE`, `DIALOG` |

Two rules every gesture keeps:

- **A release carries on from the finger.** Nothing starts again from rest after a finger lets go: a spring or a decay takes the finger's velocity as its own.
- **Momentum decides, not distance alone.** A release is judged by where it would come to rest (`project`), so a short fast flick does what a long slow drag does.

The swipe back's commit rule is still the platform's: GPUI's iOS recognizer commits past half the width or on a flick faster than 300 points a second, reading UIKit's own release velocity. `physics::commits` is the same rule by projection, for gestures the kit recognizes itself.

What follows is the research the numbers were taken from.

The models, constants and code UIKit and SwiftUI use for touch-driven motion, collected so that koan-kit can reproduce them. Units are points (pt), seconds (s) and milliseconds (ms) unless stated. Each claim is tagged with how solid it is:

- **[Apple]**: documented by Apple, or said in a WWDC session.
- **[RE]**: reverse-engineered or measured by a third party.
- **[Impl]**: a reimplementation's choice, such as Flutter's or React Navigation's, tuned against iOS.
- **[Inferred]**: worked out here from the other sources. Treat it as a hypothesis.

Sources, cited by key:

- [803] WWDC18 "Designing Fluid Interfaces": https://developer.apple.com/videos/play/wwdc2018/803/
- [10158] WWDC23 "Animate with springs": https://developer.apple.com/videos/play/wwdc2023/10158/
- [Gitter] the 803 demo code reimplemented by Nathan Gitter: https://github.com/nathangitter/fluid-interfaces (`Pip.swift`, `Spring.swift`, `Rotation.swift`)
- [Lob] Ilya Lobanov:
  - "How UIScrollView works": https://medium.com/@esskeetit/how-uiscrollview-works-e418adc47060, with a mirror at https://teletype.in/@swift-discipline/how-uiscrollview-works
  - "Deceleration mechanics of UIScrollView": https://medium.com/@esskeetit/scrolling-mechanics-of-uiscrollview-142adee1142c
  - the code: https://github.com/super-ultra/ScrollMechanics (`Sources/DecelerationTimingParameters.swift`, `RubberBand.swift`, `SpringTimingParameters.swift`, `ScrollExample/Sources/SimpleScrollView.swift`)
- [GP] Grant Paul's rubber-band tweet, as quoted at https://gist.github.com/originell/6961057
- [Flt] Flutter, `master`, under https://github.com/flutter/flutter/blob/master/packages/flutter/lib/src/:
  - `widgets/scroll_simulation.dart`, `widgets/scroll_physics.dart`, `widgets/scroll_activity.dart`, `widgets/page_view.dart`
  - `physics/friction_simulation.dart`
  - `gestures/velocity_tracker.dart`, `gestures/constants.dart`
  - `cupertino/route.dart`, `cupertino/sheet.dart`
  - `animation/curves.dart`
- [RN] React Navigation stack:
  - https://github.com/react-navigation/react-navigation/blob/main/packages/stack/src/TransitionConfigs/TransitionSpecs.tsx
  - `.../src/views/Stack/Card.tsx`
  - `.../src/utils/gestureActivationCriteria.tsx`
- [Rea] Reanimated decay: https://github.com/software-mansion/react-native-reanimated/tree/main/packages/react-native-reanimated/src/animation/decay
- [KB] Apple Developer Forums thread on the keyboard curve: https://developer.apple.com/forums/thread/48088
- [Moore] Stuart Moore's re-creation of the iOS 10 push transition: https://gist.github.com/stuartjmoore/037dda91cc25daf66cd2d6578de41285
- [AOSP] Android `OverScroller`: https://android.googlesource.com/platform/frameworks/base/+/android-13.0.0_r24/core/java/android/widget/OverScroller.java
- [WK] WebKit:
  - https://github.com/WebKit/WebKit/blob/main/Source/WebKit/UIProcess/API/ios/WKWebViewIOS.mm
  - `.../RemoteLayerTree/ios/RemoteScrollingCoordinatorProxyIOS.mm`
- Apple documentation is cited by its URL under https://developer.apple.com/documentation/.

---

## 1. Scroll deceleration (momentum)

### The model

The velocity is multiplied by the rate `d` once per millisecond [Apple: `UIScrollView.DecelerationRate`, documented as "a floating-point value that determines the rate of deceleration after the user lifts their finger"; `.normal` = 0.998, `.fast` = 0.99, given in [Gitter] `SwiftExtensions.swift` and [Lob]]. It is exponential decay, so it has a closed form [Lob, `DecelerationTimingParameters.swift`]:

```
k        = 1000 · ln d                          (1/s; negative)
v(t)     = v0 · d^(1000 t)  = v0 · e^(k t)
x(t)     = x0 + v0 · (d^(1000 t) − 1) / k
x(∞)     = x0 − v0 / k                          (exact projection)
```

For `.normal`: k = −2.0020 /s, the velocity's half-life is 346 ms, and the content travels 0.4995 s × v0.
For `.fast`: k = −10.050 /s, the half-life is 69 ms, and it travels 0.0995 s × v0.

### Apple's projection

This is the form shown on the slides of [803] and reproduced in [Gitter] `Pip.swift`:

```
project(v, d) = (v / 1000) · d / (1 − d)        // v in pt/s → pt
```

It approximates −v/k: it uses (d−1)/d in place of ln d, which holds only for d close to 1 [Lob]. The two differ by 0.1% at 0.998 (0.4990 against 0.4995 s·v) and by 0.5% at 0.99.

Use the exact form for the animation itself, so that it lands exactly where it was projected to. Either form will do for decisions such as snapping or committing. [803] applies the same projection to positions, scales and rotations: [Gitter] `Rotation.swift` projects a rotation with `.fast`.

`scrollViewWillEndDragging(_:withVelocity:targetContentOffset:)` hands velocity over in **points per millisecond** [Apple: https://developer.apple.com/documentation/uikit/uiscrollviewdelegate/scrollviewwillenddragging(_:withvelocity:targetcontentoffset:)]. Pan recognizers report points per second [Apple: `UIPanGestureRecognizer.velocity(in:)`].

### When it stops

Apple publishes no threshold. [Lob] stops once the distance still to travel is under ε = 0.5 pt, or under half a pixel for the bounce (`0.5 / UIScreen.scale`). For a decay the distance left is |v|/|k|, so stopping at ε is the same as stopping at |v| < ε·|k|: about 1.0 pt/s for `.normal`, 5 pt/s for `.fast`. Stopping time:

```
T = ln(−k · ε / |v0|) / k
```

With ε = 0.5 and `.normal`, v0 = 500 pt/s stops at 3.10 s, 2000 at 3.80 s, 5000 at 4.25 s. The long tail is what iOS looks like.

[Flt] stops when |v| < `1 / (0.05 · devicePixelRatio)` logical px/s, which is 10 pt/s at @2x, and treats 1/dpr px as zero distance.

### Flutter's iOS physics (the most carefully matched reimplementation)

`BouncingScrollSimulation` runs `FrictionSimulation(drag: 0.135, …)` with the comment "Taken from UIScrollView.decelerationRate (.normal = 0.998); 0.998^1000 = ~0.135". This is exactly the model above, with `x(t) = x0 + v0·drag^t/ln(drag) − v0/ln(drag)`.

- `.fast` adds a constant deceleration of 1400 px/s² on top of the friction.
- A fling is ignored below `minFlingVelocity` = 2 × 50 = **100 px/s**.
- `maxFlingVelocity` is **8000 px/s**, or 64000 for `.fast`.
- Times are in seconds, velocities in logical px per second.

### Contrast: Android

Android's `OverScroller` uses a spline, not exponential decay [AOSP, ported by Flutter's `ClampingScrollSimulation`]:

- duration `T = (v / v_ref)^(1/(D−1))` · D · 0.35
- position `x(t) = x0 + dist · (1 − (1 − t/T)^D)`
- D = ln 0.78 / ln 0.9 ≈ 2.358
- v_ref = friction · g · 39.37 · 160 · 0.84 / 0.35, with friction = 0.015

It stops at a finite time T. iOS never formally reaches zero and has a long tail.

### Reanimated's `withDecay` is not UIKit-accurate

[Rea] computes `v = v0 · exp(−(1 − d) · t_ms · 0.1)` (`SLOPE_FACTOR` = 0.1) and steps the position with Euler integration. With d = 0.998 that decays 10× slower than UIKit, whose exponent is ln d ≈ −0.002 per ms against Reanimated's −0.0002. Do not copy it.

### Release velocity estimation

How `UIPanGestureRecognizer` estimates velocity is undocumented.

- **Known behaviour** [RE, in the comments of [Lob] `SimpleScrollView.swift`]: the recognizer reports a non-zero velocity at `.ended` even after the finger has stopped, so the deceleration is cut when the last change came ≥ 100 ms earlier. [803] says to use the touch history, not the last position.
- **Flutter's iOS tracker** (`IOSScrollViewFlingVelocityTracker`) [Impl, fitted against the platform scroll-overlay test]:
  - It takes the last 4 samples and the 3 velocities between neighbouring pairs, each computed with dt in µs.
  - It weights them, from the oldest pair to the newest, **0.6, 0.35, 0.05**.
  - The comment explains why: this "approximates the scroll velocity of an iOS scroll view at the moment the touch was released … the scroll view usually slows down when the touch is released".
  - If the last sample is more than **40 ms** old, the velocity is 0.
- **Flutter's default (Android) tracker**: a least-squares degree-2 fit over at most 20 samples within a **100 ms** horizon, at least 3 samples, any gap over 40 ms counting as a stop.
- **Carried momentum.** iOS speeds up when flings follow one another. Flutter models it in `BouncingScrollPhysics.carriedMomentum` [Impl, power curve fitted to iOS]:
  - The carried velocity is `sign(v) · min(0.000816 · |v|^1.967, 40000)`, from the velocity at the moment of the catch.
  - It is added to the next fling's velocity if that fling goes the same way, is at least **0.5×** the carried velocity, and the finger was never stationary for more than **20 ms**.

### Code

```rust
// v in pt/s, t in s, rate per ms (0.998 or 0.99)
fn k(rate: f64) -> f64 { 1000.0 * rate.ln() }                     // 1/s, < 0
fn decay_velocity(v0: f64, rate: f64, t: f64) -> f64 { v0 * (k(rate) * t).exp() }
fn decay_position(x0: f64, v0: f64, rate: f64, t: f64) -> f64 {
    x0 + v0 * ((k(rate) * t).exp() - 1.0) / k(rate)
}
fn project(v: f64, rate: f64) -> f64 { -v / k(rate) }               // exact; Apple's slide: v/1000*rate/(1-rate)
fn decay_duration(v0: f64, rate: f64, eps_pt: f64) -> f64 {
    if v0 == 0.0 { 0.0 } else { (-k(rate) * eps_pt / v0.abs()).ln() / k(rate) }
}
// time at which the decay reaches x (for hitting an edge); None if it never does
fn decay_time_to(x0: f64, v0: f64, rate: f64, x: f64) -> Option<f64> {
    let f = 1.0 + k(rate) * (x - x0) / v0;                         // = d^(1000t)
    (f > 0.0 && f <= 1.0).then(|| f.ln() / k(rate))
}
// iOS-like release velocity from the last 4 (t_s, pos) samples, oldest first
fn release_velocity(s: &[(f64, f64); 4], now: f64) -> f64 {
    if now - s[3].0 > 0.040 { return 0.0; }
    let v = |a: (f64, f64), b: (f64, f64)| if b.0 > a.0 { (b.1 - a.1) / (b.0 - a.0) } else { 0.0 };
    0.6 * v(s[0], s[1]) + 0.35 * v(s[1], s[2]) + 0.05 * v(s[2], s[3])
}
```

Use coalesced touches on 120/240 Hz touch hardware, so that the samples are dense (`UIEvent.coalescedTouches(for:)`) [Apple].

---

## 2. Rubber-banding and overscroll

### While dragging

The formula is Grant Paul's, quoted as "iOS 6 uses a new formula for rubber-banding" [GP]:

```
b(x) = (1 − 1 / (x·c/d + 1)) · d   =   x·d·c / (d + c·x)
```

Here x is how far the finger has dragged past the edge, d is the dimension of the scroll view along that axis (its width or height), and **c = 0.55**.

- The slope at 0 is c, so content starts out moving at 55% of the finger's speed and gets stiffer from there.
- b approaches d asymptotically and never reaches it. **There is no hard maximum**; d is the limit.
- A smaller d makes it stiffer. [Lob] reproduces measured points: d = 812, x = 500 → 205; 1000 → 328; 1500 → 409.

[Flt] does not use this formula. Its friction is `0.52 · (1 − overscroll/viewport)²` applied to each drag delta, or 0.26 for `.fast`, with less friction when easing back toward the edge. Its initial slope of 0.52 is close to c = 0.55. Prefer [GP]'s closed form: it is stateless, so it cannot drift.

Apply it to the offset past the limit, both sides [Lob `RubberBand.swift`]:

```rust
fn rubber_band(x: f64, dim: f64, c: f64 /*0.55*/) -> f64 { (1.0 - 1.0 / (x * c / dim + 1.0)) * dim }
fn rubber_band_clamp(x: f64, min: f64, max: f64, dim: f64, c: f64) -> f64 {
    let clamped = x.clamp(min, max);
    let over = (x - clamped).abs();
    clamped + (x - clamped).signum() * rubber_band(over, dim, c)
}
// keep the raw (finger) offset as state and render rubber_band_clamp(raw); never feed the banded value back
```

### Releasing outside the bounds

Do not decelerate. Spring to the nearest edge with the finger's velocity [Lob]. The bounce springs differ by source:

| Source | Spring | Response | Notes |
|---|---|---|---|
| [Lob] | mass 1, stiffness **100**, damping ratio **1** (critical) | 2π/10 = 0.628 s | Stops at 0.5/scale pt. [Lob] recommends a different stiffness for "released outside" and "momentum hit the edge", with the same mass and ratio. |
| [Flt], released with no velocity | a pure exponential return, **half-life 70 ms** (λ = ln2/0.07 = 9.90 /s), "Approximation of iOS native rubber band decay rate" | n/a | Written as an overdamped spring with roots −λ and −10⁵λ. |
| [Flt], released moving | default spring, mass 0.5, stiffness 100, damping ratio 1.1 | 0.444 s | `.fast`: mass 0.3, stiffness 75, ratio 1.3. |

The sources disagree. On device the return from a still release is quick, starting fast and easing out, which favours [Flt]'s half-life for that case. The critically damped spring with v0 gives a convincing overshoot from momentum. Recommendation: for a release with no velocity, use the exponential with a 70 ms half-life. For one with velocity, use a critically damped spring with ω0 ≈ 10–14 rad/s.

### Momentum crossing the edge

Decelerate as normal until the projected path hits the edge. At that moment start a spring with **displacement 0** at the edge and the decay's velocity at the hit [Lob `SimpleScrollView.startDeceleration`; Flt `BouncingScrollSimulation`, which caps the velocity handed over at **5000 px/s** (`maxSpringTransferVelocity`)].

A critically damped spring from x = 0 with velocity v peaks at v/(ω0·e). For [Lob]'s ω0 = 10 that is v/27.2: 37 pt at 1000 pt/s, 110 pt at 3000 pt/s. The peak is not run through the rubber-band formula.

```rust
fn fling(x0: f64, v0: f64, min: f64, max: f64, rate: f64) -> Motion {
    if x0 < min || x0 > max { return Motion::Spring { to: x0.clamp(min, max), v0 }; }
    let dest = x0 + project(v0, rate);
    let edge = if dest > max { Some(max) } else if dest < min { Some(min) } else { None };
    match edge.and_then(|e| decay_time_to(x0, v0, rate, e).map(|t| (e, t))) {
        Some((e, t)) => Motion::DecayThenSpring { until: t, edge: e,
                          v_at_edge: decay_velocity(v0, rate, t).clamp(-5000.0, 5000.0) },
        None => Motion::Decay,
    }
}
```

---

## 3. Paging and snapping

**[Apple]** `isPagingEnabled` "stops on multiples of the scroll view's bounds" (https://developer.apple.com/documentation/uikit/uiscrollview/ispagingenabled). For SwiftUI's `scrollTargetBehavior`, the system first "calculates where it would naturally scroll to using its deceleration rate" and then lets the behaviour move that target (`updateTarget(_:context:)`). That is projection followed by snapping.

UIKit's exact page rule is unpublished. Observed behaviour: a flick moves at most one page from where the drag began, and a slow drag moves only if it is released past the half-way point.

**[Impl] Flutter's `PageScrollPhysics`** (the clearest reimplementation):

```
page   = offset / pageSize
page  += 0.5·sign(v)   if |v| > tolerance.velocity      (after the 100 px/s fling gate)
target = round(page) · pageSize
```

It then runs a spring (mass 0.5, stiffness 100, ratio 1.1) from the current offset with the release velocity. In effect, any real fling moves one page in its direction, and otherwise the nearest page wins.

**General snapping (`scroll-snap`, detents, carousels).** Project with the deceleration rate, pick the nearest snap point to the projected end, and limit it to ±1 item for paging. WebKit on iOS switches UIScrollView to **`.fast`** whenever the main frame has scroll snap [WK `shouldSetScrollViewDecelerationRateFast`], so snapped content decelerates with the fast rate.

```rust
fn page_target(offset: f64, v: f64, page: f64, start_page: i64, n: i64) -> i64 {
    let mut p = offset / page;
    if v.abs() > 100.0 { p += 0.5 * v.signum(); }                 // fling gate as in Flutter
    (p.round() as i64).clamp(start_page - 1, start_page + 1).clamp(0, n - 1)
}
fn snap_target(offset: f64, v: f64, rate: f64, snaps: &[f64]) -> f64 {
    let end = offset + project(v, rate);
    *snaps.iter().min_by(|a, b| (*a - end).abs().total_cmp(&(*b - end).abs())).unwrap()
}
// then: spring(response≈0.4–0.5, damping 1) from offset to target with v (see §4 for the velocity hand-over)
```

---

## 4. Springs

### Parameterisation

**[Apple]** [803] describes springs by damping ratio ζ and "frequency response". [10158] and the SwiftUI `Spring` type use a perceptual duration and a bounce.

```
mass      = 1
stiffness = (2π / response)²                      // response = duration in iOS 17 terms
damping   = 4π · ζ / response
ζ         = 1 − bounce                            (bounce ≥ 0)
ζ         = 1 / (1 + bounce)                       (bounce < 0, overdamped)   [Inferred]
```

These are checked against Apple's own example: `Spring(duration: 0.5, bounce: 0.3)` → `(mass, stiffness, damping) = (1.0, 157.9, 17.6)`, and `Spring(mass: 1, stiffness: 100, damping: 10)` → `(duration 0.63, bounce 0.5)` [Apple: https://developer.apple.com/documentation/swiftui/spring]. [Gitter] `Spring.swift` uses the identical mapping: `stiffness = pow(2π/response, 2)`, `damping = 4π·damping/response`.

The transcript of [10158] prints the bounce < 0 case garbled: "4π ÷ (duration + 4π × bounce)" is dimensionally wrong. The form above is the one consistent with "critically damped at 0, flatter as bounce → −1".

`allowOverDamping` defaults to **false**: "such cases should instead be treated as critically damped" [Apple: `Spring.init(mass:stiffness:damping:allowOverDamping:)`]. `settlingDuration` uses ε = **0.001** of the target displacement [Apple: `Spring.settlingDuration`].

### Defaults and presets [Apple]

| API | Parameters | Stiffness, damping (mass 1) |
|---|---|---|
| SwiftUI `.spring(response:dampingFraction:blendDuration:)` | the current documentation shows defaults response **0.5**, dampingFraction **0.825**, blend 0 (older SDKs had response 0.55) | 157.9, 20.7 |
| `.interactiveSpring` | response **0.15**, dampingFraction **0.86**, blend **0.25** | 1754.6, 72.0 |
| `Spring.smooth(duration: 0.5, extraBounce: 0)` | base bounce **0** | 157.9, 25.1 |
| `Spring.snappy(duration: 0.5)` | base bounce **0.15** | 157.9, 21.4 |
| `Spring.bouncy(duration: 0.5)` | base bounce **0.3** | 157.9, 17.6 |
| `Spring(duration:bounce:)` | duration 0.5, bounce 0; also the default animation in SwiftUI since iOS 17 [10158] | |
| UIKit `UIView.animate(springDuration:bounce:initialSpringVelocity:…)` | duration **0.5**, bounce **0** (iOS 17+) | |

[803] gives guidance for choosing them:

- "We recommend starting with 100% damping."
- Add overshoot only when the gesture had momentum. Now Playing opens from a tap with ζ = 1 and is dismissed by a swipe with ζ = **0.8**.
- [Gitter] uses response 0.3–0.4 with ζ 0.8–1 for the demos.

### System transitions [RE]

The keyboard curve, `UIViewAnimationCurve` 7, is a `CASpringAnimation` with **mass 3, stiffness 1000, damping 500, duration 0.5** [KB]. That is ζ = 4.56, heavily overdamped. Taken literally, that spring would still be 36% from its target at 0.5 s.

**[Inferred]** Core Animation, like SwiftUI's `allowOverDamping: false` and React Native's spring, treats ζ ≥ 1 as **critically damped at ω0 = √(k/m) = 18.26 rad/s** (response 0.344 s). That spring is 0.0011 from its target at 0.5 s and reaches the 1e-3 threshold at 0.506 s, which matches the duration of 0.5 exactly.

[RN] uses the same mass 3, stiffness 1000, damping 500 as its "Approximation of the standard iOS navigation transition" (with `overshootClamping`, rest thresholds 10), so **push/pop ≈ critically damped, response ≈ 0.34 s, settled ≈ 0.5 s**. [Moore], re-creating iOS 10, used instead a 0.35 s cubic (0.1878, 0.0023, 0.5399, 0.9629).

Dialogs and action sheets: stiffness **522.35**, damping **45.71**, mass 1, critically damped (response 0.275 s, 0.404 s long), "obtained by examining the properties of CASpringAnimation in Xcode" [Flt `cupertino/route.dart`].

### Handing velocity over from a gesture

| API | Velocity unit |
|---|---|
| UIKit `UISpringTimingParameters.initialVelocity` | **relative**: (velocity in pt/s) ÷ (distance left to the target in pt), per axis, 0 when the distance is 0 [Apple: https://developer.apple.com/documentation/uikit/uispringtimingparameters/initialvelocity] |
| UIKit `initialSpringVelocity` | the same: "a value of 1 corresponds to the total animation distance traversed in one second" |
| SwiftUI | tracks velocities automatically while a gesture is changing the properties [10158] |
| `Spring.value(…, initialVelocity:)` | absolute units of the value |

Internally, work in absolute units and convert only at an API boundary.

### Closed form (frame-rate independent)

From [Lob] `SpringTimingParameters.swift`. Here x is the displacement from the target, β = c/(2m), ω0 = √(k/m) and ωd = ω0·√(1 − ζ²).

```
ζ < 1 :  x(t) = e^(−βt) · (x0·cos ωd t + ((v0 + β x0)/ωd)·sin ωd t)
ζ = 1 :  x(t) = e^(−ω0 t) · (x0 + (v0 + ω0 x0)·t)
ζ > 1 :  r1,2 = −ω0(ζ ∓ √(ζ²−1));  x(t) = A e^(r1 t) + B e^(r2 t),
         A = (v0 − r2 x0)/(r1 − r2),  B = x0 − A
```

```rust
struct Spring { k: f64, c: f64, m: f64 }
fn spring(response: f64, zeta: f64) -> Spring {
    let k = (2.0 * PI / response).powi(2);
    Spring { k, c: 4.0 * PI * zeta / response, m: 1.0 }
}
fn spring_from_bounce(duration: f64, bounce: f64) -> Spring {
    spring(duration, if bounce >= 0.0 { 1.0 - bounce } else { 1.0 / (1.0 + bounce) })
}
fn relative_velocity(v: f64, from: f64, to: f64) -> f64 { if to != from { v / (to - from) } else { 0.0 } }
// displacement x0 (current - target), v0 absolute, returns (x, v) at t, all closed form
fn spring_eval(s: &Spring, x0: f64, v0: f64, t: f64) -> (f64, f64) { /* the three cases above */ }
fn spring_done(x: f64, v: f64, eps_pt: f64) -> bool { x.abs() < eps_pt && v.abs() < eps_pt * 10.0 }
```

---

## 5. The interactive edge swipe back

### Starting it

**[Apple]** `interactivePopGestureRecognizer` handles "a person swipes horizontally from the leading edge of the screen". It is a `UIScreenEdgePanGestureRecognizer`, whose edge region is undocumented.

- **Edge width:** about **20 pt** [RE, measured by hand, https://kiwix.lema.org/stackoverflow.com_en_all_2023-11/questions/22029582/how-to-determine-a-uiscreenedgepangesturerecognizer-s-frame; Flutter `_kBackGestureWidth = 20.0`]. React Navigation [RN] uses 50 pt (135 pt for vertical).
- **iOS 26** adds `interactiveContentPopGestureRecognizer`. It recognizes "on the entire content area … in cases that are not covered by `interactivePopGestureRecognizer`", when a person "initially pans horizontally in a leading to trailing direction" [Apple: https://developer.apple.com/documentation/uikit/uinavigationcontroller/interactivecontentpopgesturerecognizer]. So on iOS 26, swiping back from anywhere in the page is native behaviour.

### Tracking

Progress is linear and 1:1: `p = translation.x / containerWidth`, clamped to [0, 1]. No resistance is applied [Flt `route.dart`: `controller.value -= delta / width`].

### Commit rule

UIKit's is unpublished. Three practical rules agree closely:

| Source | Rule |
|---|---|
| [Flt] | if |v| ≥ **1.0 screen width/s**, go the way of the velocity; otherwise commit when p > **0.5** |
| [RN] | commit when `translation + 0.3 s · v > width/2` |
| [803] (projection) | commit when `p + project(v, 0.998)/width > 0.5` |

The rules are consistent: projection with `.normal` maps 1 width/s to 0.499 widths, so from p = 0 a fling of 1 width/s lands on the half-way threshold, as in Flutter's.

```rust
fn commit_back_swipe(progress: f64, v_pt_s: f64, width: f64) -> bool {
    let projected = progress + project(v_pt_s, 0.998) / width;
    if v_pt_s < -50.0 { return false; }       // moving back toward the edge: always cancel
    projected > 0.5
}
```

### Finishing or cancelling

- [Flt]: **350 ms** on `fastEaseInToSlowEaseOut`, a three-point cubic through (0.056, 0.024), (0.108, 0.3085), (0.198, 0.541), (0.3655, 1.0), (0.5465, 0.989), "determined through rigorously eyeballing native iOS animations".
- [Inferred] Better for koan-kit: the same critically damped push spring (ω0 ≈ 18.3 rad/s), started from the current progress with the finger's velocity (relative: v / remaining distance). That hands over continuously, and it is the same curve as a push that was not interactive.
- [Apple] `UIPercentDrivenInteractiveTransition` finishes in real time at `completionSpeed` 1. The default `completionCurve` for custom transitions is `.easeInOut`.

### The page underneath

| Effect | [Flt] | [Moore] (iOS 10) |
|---|---|---|
| Parallax: the page below moves from **−1/3 width** to 0, at ~33% of the top page's speed | −1/3 width (`_kMiddleLeftTween`) | **−1/4** width |
| Dim over the page below, fading out with p | `0x18000000` (black, α ≈ 0.094) | black, α **0.1** |
| Shadow on the leading edge of the top page | a faint gradient, `0x04000000` → transparent | a **6 pt** shadow image, fading as the page moves |

Push uses the same mapping in reverse.

---

## 6. Sheets, drawers and swipe-to-act rows

**Drag to dismiss a sheet** [Flt `cupertino/sheet.dart`, Impl]:

- Progress is the drag as a fraction of the sheet's height.
- Dismiss on a downward fling of ≥ **2.0 sheet heights/s**, or a release past **0.52**.
- Otherwise it returns in **300 ms** with `easeOut`.
- Dragging up past the top stretches the top gap from 8% to 7.2% of the height, a resistance that springs back in 180 ms.
- The card underneath scales by 1 − 0.0835.

**[Inferred] The rule that matches iOS's feel:** dismiss when `y + project(v, 0.998) > H/2`. Use a 0.8 damping ratio for a dismissal with momentum, and ζ = 1 for a return, as [803] does for Now Playing. Above the largest detent, resist with `rubber_band` (§2, d = sheet height). Between detents, snap to the detent nearest the projected end, as in §3.

**Drawers and picture-in-picture** [803, Gitter `Pip.swift`]: take the projected endpoint with `.normal`, choose the nearest anchor, and animate with `spring(response: 0.4, ζ: 1)` and the relative initial velocity.

**Swipe-to-act rows.** UIKit's full-swipe threshold (`performsFirstActionWithFullSwipe`) is undocumented. The Flutter iOS-clone package `flutter_swipe_action_cell` triggers at **0.75 × cell width** (https://pub.dev/documentation/flutter_swipe_action_cell/3.1.5/core_cell/SwipeActionCell/fullSwipeFactor.html).

Suggested model [Inferred]:

- While dragging past the total width of the action buttons, resist with `rubber_band`.
- On release, open to the action width if `x + project(v) > actionWidth/2`.
- Trigger the full-swipe action if `x + project(v) > 0.75·W`, or if the finger was held past that point.
- Snap with a critically damped spring of response ≈ 0.3 s.

---

## 7. Gesture arbitration

**Hysteresis (touch slop).** "Before we can be sure it's a swipe, the touch has to move a certain distance … This distance is called hysteresis, and is usually **10 points** in iOS" [803]. For comparison, Flutter uses `kTouchSlop` = 18 px, 36 for paging, but on iOS it adds `dragStartDistanceMotionThreshold` = **3.5 px**.

**No jump when the drag starts.**

- [Flt] defaults to `DragStartBehavior.start`: the drag starts from where it won the arena, not from the touch-down point.
- On iOS, once motion breaks its threshold it eases in, applying `min(threshold/3, delta)` on the first frame. A first delta over **24 px** counts as a deliberate fling and passes through unchanged.
- [803]: "respect the relative position, and never use the center … as the dragging point".

**Direction lock** [Apple `isDirectionalLockEnabled`, default false]: if the drag begins "in one general direction (horizontally or vertically), the scroll view disables scrolling in the other direction. If the drag direction is diagonal, then scrolling doesn't lock". The angle is undocumented; reports say locking fails near 45° [RE].

[Inferred] Lock to an axis when, at the moment the slop is crossed, |major| ≥ 2·|minor| (about 26.6°). Otherwise allow free movement until the drag ends.

**Horizontal back swipe against vertical scrolling.**

- [RN]: the back pan activates after **5 pt** of horizontal travel (`activeOffsetX: 5`) and fails once vertical travel exceeds **±20 pt** (`failOffsetY`). Its vertical form fails once horizontal travel exceeds ±15 pt.
- UIKit: the edge pan begins only for touches in the edge region, and on iOS 26 the content pop only for initially horizontal pans that nothing else claims.

Rule for koan-kit: a horizontal recognizer claims the touch if its axis crosses its slop first and the touch began in the edge region, or (as on iOS 26) anywhere when no horizontal scroller under the finger can still scroll toward the leading edge.

**Catching a fling.** A touch during deceleration stops it at once: [Lob] calls `stopOffsetAnimation()` in `touchesBegan`, so the content can be handled or scrolled from where it stopped. The velocity at the moment of the catch feeds carried momentum (§1).

**A tap that stops a fling is not a tap.** [Flt] ignores pointers on children while a touch drag or fling is active (`shouldIgnorePointer`), so the touch-down that catches a fling never reaches the content. UIKit behaves the same in practice: table rows do not select on the tap that stops a scroll [RE].

**Tap or scroll (`delaysContentTouches`, default true)** [Apple]: UIScrollView "temporarily intercepts a touch-down event by starting a timer … If the timer fires without a significant change in position, the scroll view sends tracking events to the touched subview. If the user then drags their finger far enough before the timer elapses, the scroll view cancels any tracking in the subview and performs the scrolling itself". After that, `touchesShouldCancel(in:)` returns true for non-`UIControl` views, so a later drag can still steal the touch from them; it returns false for controls.

**The length of the timer is undocumented.** The widely quoted 150 ms is unsourced: no primary source was found. Flutter's analogue is `kPressTimeout` = **100 ms** before it shows a press highlight.

[Inferred] Recommendation: delay the highlight 100–150 ms, deliver the tap on release if the touch never crossed the slop, and cancel the highlight when it does.

**Tap tolerance.** [803] says to give taps an extra margin, so that a touch moving during the press does not cancel. UIControl keeps "inside" until the finger is about 70–100 pt outside the control's bounds [RE, anecdotal, https://lists.apple.com/archives/cocoa-dev/2011/Jul/msg00327.html].

**Detecting a pause.** [803]: to tell that the finger paused, watch for a spike in its acceleration rather than a timer. Flutter: a pointer counts as stopped after **40 ms** without a move, and momentum is lost after **20 ms** stationary.

---

## 8. Reduce Motion

**[Apple] system behaviour.** With Reduce Motion on, "screen transitions … use the dissolve effect" instead of zoom or slide, and the parallax of the wallpaper, apps and alerts is disabled (https://support.apple.com/en-us/HT202655). `UIAccessibility.prefersCrossFadeTransitions` is true when both Reduce Motion and "Prefer Cross-Fade Transitions" are on (iOS 14+). That setting reduces the sliding of controls that appear and disappear.

**[Apple] HIG guidance** (https://developer.apple.com/design/human-interface-guidelines/accessibility):

- "Tightening animation springs to reduce bounce effects"
- "Tracking animations directly with people's gestures"
- "Avoiding animating depth changes in z-axis layers"
- "Replacing transitions in x-, y-, and z-axes with fades"
- "Avoiding animating into and out of blurs"

SwiftUI's `accessibilityReduceMotion` asks for avoiding "large animations, especially those that simulate the third dimension".

What koan-kit should do:

- **Scroll physics: unchanged.** Deceleration, rubber-banding and paging are direct manipulation, and HIG says to keep tracking gestures.
- **Springs:** set bounce to 0 (ζ = 1) and keep the response.
- **Push/pop and sheets that are not interactive:** cross-fade (opacity 0→1, 0.2–0.3 s) in place of a slide, at least when `prefersCrossFadeTransitions` is set.
- **Interactive back swipe:** still tracks the finger, which is the HIG's "track gestures directly". Drop the parallax on the page underneath, and finish with ζ = 1.
- **Turn off:** zooms out of a press, flying artwork, shimmer, decorative drift.

---

## 9. Frame-rate independence (60/120 Hz, ProMotion)

- **Evaluate in closed form against the time of the frame being drawn, not the time the callback runs.** CADisplayLink's `targetTimestamp` is "when the next frame displays" [Apple: https://developer.apple.com/documentation/quartzcore/cadisplaylink/targettimestamp].
  - A decay is `x0 + v0·(e^{k t}−1)/k`; a spring uses the closed form in §4; t = target_timestamp − start.
  - Both are exact at any rate, and identical at 60, 120 or a variable refresh rate. They cannot drift and do not depend on dt.
- **Step only when you have to** (velocity-dependent effects, as rubber-banding during a fling would be). Then use the exact per-step factor:
  - For the decay, `v ← v · d^(dt_ms)`, `x ← x + v_prev·(d^(dt_ms) − 1)/(ln d)/1000` (the exact integral over the step), never `x += v·dt`.
  - [Rea] uses Euler integration with dt capped at 64 ms, which drifts and differs between 60 and 120 Hz.
  - For a spring, step with the exact matrix exponential, or with semi-implicit Euler sub-stepped at ≤ 1 ms. [Flt] evaluates its `Simulation`s analytically at elapsed time.
- **Rebase when you retarget.** On an interruption or retarget, read (x, v) from the closed form at the current time and start a new segment from them. That preserves velocity, which is what SwiftUI's springs do ("preserving velocity from one animation to the next") [Apple: `Animation.spring`].
- **Touch input is sampled more often than the display.** Use coalesced touches for velocity and the display timestamp for drawing. During a drag, position the content from the latest touch (or predicted touches) rather than from interpolated physics.
- **Durations of spring segments.** Precompute when it ends with a threshold ([Lob]: 0.5 pt for a decay; 0.5/scale for a spring; Apple's `settlingDuration` uses 1e-3 of the displacement), so the animation can stop requesting frames.

```rust
// one frame, frame-rate independent
fn sample(seg: &Segment, target_ts: f64) -> (f64, f64) {
    let t = (target_ts - seg.start).max(0.0);
    match seg.kind {
        Kind::Decay { x0, v0, rate } => (decay_position(x0, v0, rate, t), decay_velocity(v0, rate, t)),
        Kind::Spring { ref s, to, x0, v0 } => { let (x, v) = spring_eval(s, x0 - to, v0, t); (to + x, v) }
    }
}
```

---

## Constants

| Constant | Value | Unit | Source / confidence |
|---|---|---|---|
| Deceleration rate `.normal` | 0.998 | per ms (k = −2.002 /s) | Apple / [Gitter] |
| Deceleration rate `.fast` | 0.99 | per ms (k = −10.05 /s) | Apple / [Gitter] |
| Projection, `.normal` | 0.4995 · v (Apple's slide: 0.499) | s | [Lob] / [803] |
| Stop threshold (distance left) | 0.5 | pt (≈ 1 pt/s at `.normal`) | [Lob], Impl |
| Velocity ignored if last move older than | 100 ([Lob]) / 40 ([Flt]) | ms | RE / Impl |
| iOS release-velocity weights (oldest → newest pair) | 0.6 / 0.35 / 0.05 | n/a | [Flt] Impl |
| Minimum fling velocity | 100 | pt/s | [Flt] Impl |
| Maximum fling velocity | 8000 | pt/s | [Flt] Impl |
| Carried momentum | 0.000816·|v|^1.967, ≤ 40000; needs ≥ 0.5× it and ≤ 20 ms stationary | pt/s | [Flt] Impl |
| Rubber band c | 0.55 | n/a | [GP] RE |
| Rubber band d | the view's dimension along the axis | pt | [GP] |
| Bounce spring (Lobanov) | m 1, k 100, ζ 1 (response 0.628 s) | n/a | [Lob] |
| Return after a still release | exponential, half-life 70 | ms | [Flt] Impl |
| Velocity handed into the bounce, at most | 5000 | pt/s | [Flt] Impl |
| Spring stiffness | (2π/response)² | 1/s² (mass 1) | Apple |
| Spring damping | 4π·ζ/response, ζ = 1 − bounce | 1/s | Apple |
| SwiftUI `.spring` default | response 0.5 (formerly 0.55), ζ 0.825 | s | Apple |
| `.interactiveSpring` | response 0.15, ζ 0.86, blend 0.25 | s | Apple |
| `.smooth` / `.snappy` / `.bouncy` | duration 0.5; bounce 0 / 0.15 / 0.3 | s | Apple |
| UIKit `animate(springDuration:)` default | 0.5, bounce 0 | s | Apple |
| Settling ε | 0.001 × displacement | n/a | Apple |
| Keyboard / push-pop spring | m 3, k 1000, c 500 → effectively critical, ω0 18.26 rad/s, ≈ 0.5 s | n/a | [KB] RE, [RN]; critical damping Inferred |
| Dialog / action-sheet spring | k 522.35, c 45.71 (critical), 0.404 s | n/a | [Flt] RE |
| UIKit `initialVelocity` | v / distance left | 1/s | Apple |
| Edge-swipe region | ≈ 20 | pt | RE, [Flt] |
| Back-swipe commit | |v| ≥ 1 width/s by direction, else p > 0.5 (≡ projection with 0.998 > 0.5) | n/a | [Flt], [RN], [803] |
| Back-swipe completion | 350 ms `fastEaseInToSlowEaseOut` | ms | [Flt] Impl |
| Parallax of the page underneath | −1/3 ([Flt]) / −1/4 ([Moore]) | × width | Impl / RE |
| Dim of the page underneath | α 0.094–0.1, black | n/a | [Flt] / [Moore] |
| Sheet dismissal | ≥ 2 heights/s, or > 0.52; 300 ms return | n/a | [Flt] Impl |
| Hysteresis (pan slop) | 10 | pt | [803] Apple |
| Back-swipe activation / vertical fail | 5 / ±20 | pt | [RN] Impl |
| Big first delta counts as a fling | 24 | pt | [Flt] Impl |
| Press highlight delay | 100 ([Flt]); 150 often quoted, unsourced | ms | Impl / unverified |
| Full-swipe row action | 0.75 × width | n/a | Flutter package, unverified for UIKit |
| Snap/paging rate | `.fast` (WebKit, with scroll snap) | n/a | [WK] |

## Where the sources disagree, and what is uncertain

- **Bounce-back.** [Lob] uses a critically damped spring, ω0 = 10. [Flt] uses an exponential with a 70 ms half-life for a still release and a spring of ω0 14, ζ 1.1 otherwise. Device feel favours Flutter for a still release. Neither is a published constant.
- **Release velocity.** Apple publishes nothing. Flutter's weighting deliberately leans toward older samples to imitate the slowing at lift-off.
- **Overdamped system springs.** The 0.5 s keyboard/push spring only settles in 0.5 s if it is evaluated as critically damped. That is an inference, consistent with SwiftUI's documented `allowOverDamping: false` and with React Native's spring.
- **The `bounce < 0` damping formula.** The transcript of [10158] prints it garbled; the 1/(1+bounce) form above is inferred.
- **Not published anywhere found:** UIKit's paging rule, the edge width, the direction-lock angle, the timer of `delaysContentTouches`, and the commit rule of the native back swipe. The values above are reimplementations tuned by eye or measured by third parties.
- **Reanimated's decay** uses 0.1 × (1 − d) per ms and is about 10× slower than UIKit. Do not copy it.
