## tones

Text and icons take a [`Tone`], which each appearance gives its own colour. The colours are the web kit's, value for value.

## the accent

There is one accent in a window, read from `Look`. An app sets it with `KoanTheme::set_accent`, from any colour: `Accent::of` moves that colour to where it reads on both grounds. A change settles on the GPU and draws no view again.
