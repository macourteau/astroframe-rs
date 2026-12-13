//! The sample observer: the one public trait on the write surface.

/// What a [`Writer`](crate::Writer) shows the runs it accepts to.
///
/// A writer an opener returns has [`NoObserver`]. The observer is a type parameter of the
/// writer so that a writer without one carries nothing for it.
pub trait SampleObserver {}

impl<T: SampleObserver + ?Sized> SampleObserver for &mut T {}

/// The observer of a writer that has none.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoObserver;

impl SampleObserver for NoObserver {}
