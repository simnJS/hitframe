//! Tiny parallel-map helper: rayon on native targets, a plain loop on wasm32
//! (browsers have no threads without SharedArrayBuffer + atomics).

/// `items.map(|x| f(&mut init(), x))` in parallel, order preserved. `init` is
/// called once per worker (e.g. to open a per-thread zip reader).
#[cfg(not(target_arch = "wasm32"))]
pub fn par_map_init<T, S, R>(
    items: &[T],
    init: impl Fn() -> S + Sync + Send,
    f: impl Fn(&mut S, &T) -> R + Sync + Send,
) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    use rayon::prelude::*;
    items.par_iter().map_init(init, f).collect()
}

#[cfg(target_arch = "wasm32")]
pub fn par_map_init<T, S, R>(
    items: &[T],
    init: impl Fn() -> S + Sync + Send,
    f: impl Fn(&mut S, &T) -> R + Sync + Send,
) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    let mut state = init();
    items.iter().map(|item| f(&mut state, item)).collect()
}
