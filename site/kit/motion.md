## drawn by the GPU

Motion is written as keyframes: where a value goes, when, and along which curve. A shader works out the value each time the window is presented, so something moving costs no layout or paint, and no view runs a timer. Under Reduce Motion a value goes straight to its end.

## which to use

[`Veil`], [`Rise`] and [`SlideUp`] bring sheets and panels in, and [`Fading`] takes one away. [`Glide`] moves a value on its own between renders, such as a seek bar's playhead. [`Animated`] and [`AnimatedQuad`] are what the rest are built on, for a component of an app's own.

## under a finger

Scrolling, swipes and sheets follow the system's own physics: [`Decay`] for what a flick leaves behind, and [`Spring`] with the system's presets for what settles. [`PageStack`] pushes and pops pages with the swipe back.
