//! Optional ReShade add-on. ReShade supplies every callback and object.

#[cfg(any(windows, test))]
mod primary;

#[cfg(windows)]
mod reshade;
