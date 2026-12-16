## pages decide what, the kit decides how

A page chooses its content, its order, the actions a header or menu offers and what an empty page says. It does not choose where things sit or how they look: no `px(…)`, colour, font size, margin or row height of its own, and no header, row or menu built from a `div()`.

`koan_kit::app` re-exports the parts of GPUI a page needs to be a view and leaves out the ones that choose a look, so going round the kit does not compile. `koan_kit::raw` is GPUI whole, for the rare case nothing in the kit serves. Each use of it carries a comment saying why. When a page needs something no container offers, the container gains it, and every page has it.

## every component

A component takes an id first when a person can act on it. The id keeps its focus, hover and scroll between frames, so it is unique in its window and the same each time.

A control holds no value. It is given the one to show, and its `on_change` or `on_click` reports what a person did; the view stores that and draws again. [`TextField`] is the exception: its text, caret and undo live in a `FieldState` the view keeps.

Colours and sizes are named by what they are for, as a [`Tone`] or a [`TypeRole`]. Names that come from a person, such as a title, go to a `data` constructor where there is one, and keep their case.

## the look

`Look::of(window, cx)` is the theme as a window has it: the palette for its appearance, the type and spacing at the person's text size, and the accent. Components read it themselves. A page reads it only to pass to a container that asks, as `Form::build` does.

## the system's settings

Reduce Motion, Increase Contrast, Reduce Transparency and the system's text size are read where the platform has them, and every component follows them.

## touch and narrow windows

The same components run on iOS. `Look::touch` says a finger is the pointer, and every control then keeps a target of 44 points. `Look::compact` says the window is a touch window narrower than 660 points. A page asks it each frame to choose a layout, and never asks which device it is on.
