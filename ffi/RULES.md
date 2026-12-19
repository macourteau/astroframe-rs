The rules every function follows:

- **Version**: check `af_abi_version() == AF_ABI_VERSION` before any other call, since the
  library that is loaded may not be the one this header came from. The C++ wrapper does it
  itself.
- **Handles** (`af_reader`, `af_plan`, ...) are opaque. One given through an `out` parameter, or
  returned by a `_new` or `_clone` function, belongs to the caller, who frees it exactly once with
  its `_free`, also after a call that spends it. Any other returned handle, and one passed to a
  callback, is borrowed and is never freed. A `_free` function ignores null.
- **Borrowing**: a borrowed handle, an `af_str`, an `af_samples` and every struct that holds one
  are valid until the handle they were read from is freed or changed, or, in a callback, until it
  returns. A string is UTF-8, is not NUL-terminated, and a null `data` means absent. A
  path may be any bytes on Unix.
- **Errors**: a fallible function returns an `af_status` and, when `error` is not null, stores an
  `af_error` there that the caller frees. On failure the other `out` parameters are left as they
  were, and on success `error` is, so set both to null first. A null required argument is
  `AF_STATUS_INVALID_REQUEST`. A function that returns no status aborts the process on a null
  handle, and a function that returns `bool` gives false when there is nothing to store or nowhere
  to store it.
- **Enums** cross as `uint32_t`. 0 means absent, or a value this ABI does not know, except where an
  enum defines it. Open-ended names (a property type, an image type, an orientation) cross as
  their text.
- **Buffers** the library fills are initialized by the caller, aligned for their type, and overlap
  no other argument.
- **Callbacks** must not unwind into the library, and must not use the handle whose call they run
  in. They run on the thread that makes the call. A `destroy` runs once, when the library drops the
  context, also when the call it was passed to fails.
- **Threads**: a handle may move between threads, its contexts with it, and is never used from two
  at once. The exception is `af_options`: `af_options_plan` may run concurrently if the converters
  allow it.
