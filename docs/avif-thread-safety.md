# AVIF decoder thread-safety audit

## Summary

**Inconclusive. Keep the current worker-local decoder.** The pinned Linux implementation looks compatible with a synchronized, exclusive handoff between calls. The public APIs reviewed give no general migration guarantee. The [worker-local I/O correction](#worker-local-io-correction) addresses the original callback registration and borrowing concerns. The experiments below establish observable behavior on one platform. They cannot justify a blanket unsafe trait implementation.

## Scope and assumptions

Baseline [2975599](https://github.com/krmykd/r9view/tree/29755997b16cdaf4eca2fa04b4af7e041850794f) includes PRs #35 and #36. The question is whether a **single owner** can move a partially consumed AVIF decoder to another thread, resume and destroy it there. Each call including its callbacks must finish before publication. The receiver acquires ownership through synchronization. This covers a cache eviction on a third thread as well. There is no concurrent use of one handle and no proposal for Sync.

An unsafe Send implementation would permit *any* safe owner to move and drop the value, including after the creating thread exits. Restricting the viewer's current scheduling alone cannot establish that property.

## Audited versions and build configurations

[Package build](../tools/build-avif.sh) uses these upstream tag archives. Both local archive hashes matched the script.

| Source | Peeled commit | SHA-256 |
| --- | --- | --- |
| libavif v1.3.0 | `1aadfad932c98c069a1204261b1856f81f3bc199` | `0a545e953cc049bf5bcf4ee467306a2f113a75110edf59e61248873101cd26c1` |
| dav1d 1.5.3 | `b546257f770768b2c88258c533da38b91a06f737` | `cbe212b02faf8c6eed5b6d55ef8a6e363aaab83f15112e960701a9c3df813686` |

The distribution uses release static archives, system lookup of dav1d in a private prefix, dav1d as the sole enabled codec, external libyuv and libsharpyuv off. libavif still builds bundled scaling routines. The static probe used Meson release and CMake Release with these options. [build.rs](../build.rs) uses pkg-config and bindgen. Its static check locates archives. The regular build accepts libavif 1.3 or later. The codec availability check and explicit dav1d choice in [avif.rs](../src/formats/avif.rs) select the backend but cannot identify downstream patches, build options or the runtime ABI. System packages and future releases need their own evidence.

## Ownership and lifetime model

[Media::stream](../src/media/animation.rs) consumes up to two frames. The [pool](../src/media/decoder/pool.rs) publishes a [Snapshot](../src/media/decoder.rs) containing shared pixels and replay information. The iterator, file-backed cursor and codec die on the speculative worker. Restoring an incomplete loop opens a verified input and reconstructs the stream when advancing past frame two. The proposed optimization would retain a live file and codec per cached animation and change the resource accounting.

`Stream` erases the concrete iterator without a Send bound. Even after a successful wrapper audit, the erased stream would require an AVIF-specific transfer representation or an independently justified bound on every captured type. This review covers the private AVIF owner only.

## libavif audit

The [public header](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/include/avif/avif.h#L1086-L1133) specifies range lifetime, ownership and read behavior. The [decoder workflow](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/include/avif/avif.h#L1400-L1440) specifies call order and object lifetimes. Neither section explicitly promises caller migration, including destruction after a failed operation. Thread counts describe internal parallelism.

| Inspected entry point | Observation in the pinned source |
| --- | --- |
| [avifDecoderCreate, avifDecoderDestroy, avifDecoderSetSource and avifDecoderSetIO](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/read.c#L4959-L5010) | The decoder is heap allocated. The default thread count is one. SetIO stores the pointer and releases previous I/O. SetSource resets the selected source. Destroy cleans decoder data, calls the I/O destructor if present and frees the allocation. |
| [avifDecoderParse](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/read.c#L5173) and [sample reads](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/read.c#L5142-L5164) | Parsing and sample preparation call the I/O function directly. Nonpersistent sample contents are copied. Item extents and metadata also use the reader. No queued Rust I/O callback was found. |
| [avifDecoderNextImage](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/read.c#L6747) | Advances decoder-owned indices, tiles and timing. Color and alpha may have distinct codecs. Borrowed planes must be consumed before advancing or destroying. |
| [avifRGBImageSetDefaults](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/avif.c#L698) and [avifImageYUVToRGB](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/reformat.c#L1645) | RGB defaults to one thread. The optional parallel path joins created threads before returning on normal completion. The audited path uses caller-owned RGBA storage and the built-in conversion. |
| [avifDecoderDataClearTiles and avifDecoderDataDestroy](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/read.c#L1086-L1145) | Cleanup visits allocated inputs, images and codecs including shared color and alpha ownership. A failed parse or a partial sequence still needs one destroy. |

[Allocation](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/mem.c) uses malloc/free. The [codec registry](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/avif.c) is initialized statically. I found no creator-thread check, saved caller TLS pointer or per-thread cleanup requirement on these paths. Separate contexts may execute concurrently under the inspected defaults. Revisit external conversion, scaling, custom allocators and any added backend independently.

## dav1d audit

[codec_dav1d.c](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/src/codec_dav1d.c#L33-L156) obtains defaults, sets frame delay to one and clamps the decoder thread count. It opens a context lazily, wraps sample memory with a no-op free callback, sends data, receives pictures and retains a referenced picture backing borrowed planes. libavif owns the sample bytes. The no-op callback cannot extend their lifetime. The backend unreferences its picture and closes its context during destruction.

- [dav1d_open, dav1d_send_data, dav1d_get_picture, dav1d_flush and dav1d_close](https://github.com/videolan/dav1d/blob/1.5.3/src/lib.c) use context-owned state. Process initialization uses pthread_once. One task thread and one frame context take the synchronous path. The caller executes the decode. More threads can leave work running after an API call. Flush signals cancellation and waits on the task condition variables. Close signals termination and joins created workers before dismantling context storage. Partial initialization has its own cleanup path.
- [Picture allocation](https://github.com/videolan/dav1d/blob/1.5.3/src/picture.c), [reference release](https://github.com/videolan/dav1d/blob/1.5.3/src/ref.c) and [memory pools](https://github.com/videolan/dav1d/blob/1.5.3/src/mem.c) use reference counts, atomic final release and pool mutexes. The default allocator has no application thread cookie. The [allocator contract](https://github.com/videolan/dav1d/blob/1.5.3/include/dav1d/picture.h#L108-L147) identifies the calling thread and possible frame threads. [Data callbacks](https://github.com/videolan/dav1d/blob/1.5.3/include/dav1d/data.h) can run on the last releaser. These rules concern callbacks. They do not grant arbitrary migration of the context.
- [dav1d.h](https://github.com/videolan/dav1d/blob/1.5.3/include/dav1d/dav1d.h) documents context ownership and closing. I found no same-thread close requirement or explicit sequential handoff guarantee. Default initialization and independent contexts show no dependency on the lifetime of the opening thread. Preserve default callbacks, logging and CPU settings. A process-wide override or thread-affine allocator would change the analysis.
- The [Rust dav1d wrapper](https://docs.rs/dav1d/latest/src/dav1d/lib.rs.html) implements Send for its generic decoder. Its allocator and wrapper invariants cover a different ownership graph. It cannot establish the validity of r9view's libavif I/O pointer.

## Worker-local I/O correction

The original review covered commit `2975599`. The baseline sections and transfer probe below describe that revision. The following changes apply to the [current AVIF wrapper](../src/formats/avif.rs) after the audit. The thread-transfer verdict remains **Inconclusive**.

### Ownership and registration

Previously the decoder retained a pointer derived from a mutable borrow of a Box that later moved into the frame iterator. Stable heap placement alone did not establish the validity of that borrow. The callback also borrowed the header together with the mutable input state.

The reader now starts in a Box before native allocation. Failure to create the native decoder drops that Box normally. On success, `Box::into_raw` transfers the allocation to a named `NonNull<RangeReader>` field alongside the native decoder handle. The wrapper assumes both destruction obligations before parsing. Moving it into the iterator moves only those handles. The registration pointer is a direct cast of the allocation pointer. The C layout places the I/O header at offset zero, so the inverse cast retains the allocation's provenance. Never derive the registered address through a new borrow of the header.

### Callback invariants

The decoder must serialize reads without reentry. Each read loads the size hint through the raw header pointer and borrows only the cursor and scratch vector as disjoint mutable fields. The output record must be separately writable. The native caller must finish with the previous nonpersistent range before issuing another read. The vector can then grow. Its returned data remains valid until that next read or destruction.

The callback checks bounds before subtraction and reserves capacity before resizing. Reserve, seek and read errors return native status codes. The concrete reader uses checked positions and fallible I/O. The non-unwinding C ABI terminates the process on an unexpected escaping panic. It cannot unwind through libavif. Keep future callbacks free of panic paths and foreign reentry.

### Destruction and failures

Rust owns the I/O allocation throughout. The destroy callback is null. Decoder drop calls avifDecoderDestroy while the header, cursor, input and final range are live. Only after that call returns may the owner reconstruct and drop the original Box exactly once. Creating another owner or reclaiming the reader during a callback would break this ordering.

Parse, track selection and initial dimension errors return through the local owner. After construction the frame iterator owns the same destructor. An error during frame validation, input, cancellation or RGB conversion leaves that iterator responsible for cleanup until dropped. A still, an abandoned stream and an exhausted animation all use this path. The returned RGBA image owns its pixels independently.

### Verification of the correction

- Rust 1.92.0 on x86-64 Linux passed the locked all-target check, standard tests and Clippy with warnings denied. The file and memory paths agreed on pixels, dimensions, delays and play counts for the still and all three sequence frames. Tests also exercised invalid input, truncation before and after parse, early drop, cancellation and repeated file owner release.
- Nightly Miri with strict provenance passed `cargo +nightly miri test --locked --lib callback_ranges_without_native_decoder` with `MIRIFLAGS=-Zmiri-strict-provenance`. This directly exercised the registered Rust function pointer including EOF, flags, arbitrary offsets, short reads at the boundary, zero length, buffer growth and reclamation. Native code was outside this test.
- Nine AVIF library tests passed with the static C AddressSanitizer builds described below. Leak detection was disabled. Valgrind was unavailable. Allocation exhaustion, source-selection failure, dimension rejection and RGB conversion failure were reviewed by control flow without fault injection.

The public native migration contract, callback scheduling in other builds and cancellation ownership on promotion remain open. The original experimental probe in this document uses the former tuple fields and must be reproduced on its historical baseline.

## Rust FFI and custom I/O audit at the original revision

The original names were `Decoder(NonNull<avifDecoder>, Box<RangeReader>)` and `read_range`. The wrapper owns one native allocation. The local pointer copies in open and next_frame are non-owning. The iterator captures one owner, calls next_frame exclusively and copies the output into a Rust image before returning. Drop calls avifDecoderDestroy before field destruction, including on early returns after registration. Keep the library loaded and the I/O allocation alive throughout teardown. No codec image reference or RGBA output pointer may outlive its call.

`#[repr(C)]` puts avifIO first. The registered pointer is derived from the whole reader. The default zeroed fields leave destroy absent and persistent false. read_range casts back to the enclosing type, takes exclusive access, rejects flags and past-EOF offsets, truncates reads, resizes scratch storage and writes a borrowed range. At EOF the logical length is zero. The next callback may clear or reallocate that vector. C must finish using the previous range first. Direct reads in the inspected source are synchronous and serial. Concurrent callbacks, reentrancy, unwinding across C or a retained borrow during mutation would violate this design.

**Address stability alone is insufficient.** The callback pointer originates from a mutable borrow of the boxed allocation before the owner moves into the iterator. The [Rust Box aliasing guidance](https://doc.rust-lang.org/std/boxed/index.html#considerations-for-unsafe-code) specifically warns about raw pointers derived from a box after moving or mutably borrowing the box. This deserves review even on the current single-thread path. The callback also forms a mutable reference over the I/O header C retains. A future design should use a self-contained raw allocation with a single explicit reclamation after native destruction, narrow callback access to the reader and scratch fields, and review provenance, overlapping references and unwinding separately. Pinning an address alone does not establish those properties.

[Input, Reader and Cancel](../src/media/input.rs) passed compile-time Send checks. Memory owns an Arc of immutable bytes. File input owns an Arc of an open file and uses positional reads with a private cursor. Moving the cursor keeps the descriptor alive even across rename. Metadata checks and cancellation are independent of ownership. File reads check a shared atomic stop flag in chunks of at most 64 KiB. Memory reads have no such flag. Cancellation cannot interrupt arbitrary native work or revoke a callback's live buffer.

## Thread transfer and destruction

Transfer only at a quiescent API boundary after all callbacks return. A channel, joined thread or equivalent synchronization must publish all writes and transfer the only destruction right. After receipt the new owner can attempt continuation or drop. The examined paths have no saved creator-thread handle. Dropping during a native call would race its context and callback. During an error, first return through C, keep the input installed, and destroy exactly once. Do not continue decoding a failed context without a documented reset.

The [pool](../src/media/decoder/pool.rs) currently stops the per-job token when the receiver drops. A retained file reader would therefore inherit a stopped token, and a reused worker can still reference the previous flag. A future handoff needs an explicit change of cancellation authority at result acceptance, with display retirement and cache eviction able to interrupt later reads independently of the speculative pool. Test that protocol separately with the existing shared shutdown deadline.

## Experimental verification

Ubuntu 26.04.1 x86-64, Rust 1.92.0 test profile, GCC 15.2.0. A disposable archive of the baseline exposed the private owner after parse. The probe duplicated initialization through source selection, bypassed iterator erasure and used the real read_range, input cursor, next_frame and Drop. A single-use boxed pointer passed through scoped thread creation or join transferred ownership for this experiment. That bypass of the type system is itself an unproven assumption. No trait implementation was added.

A same-thread file run supplied the reference. Each comparison checked every RGBA byte, dimensions and Rust frame delay. The probe checked declared count and raw repetition field before and after transfer. All reported repetition values were -1 (infinite, printed as unsigned 4294967295). The fixture set gives no finite-loop coverage. Reading past the last frame was an intentional error probe outside normal iterator bounds.

| Sequence | Output | Frames |
| --- | --- | ---: |
| r9view cycle.avifs | 48 × 32 | 3 |
| Generated 10-bit YUV420 | 640 × 360 | 4 |
| Generated 10-bit YUV420 | 1920 × 1080 | 4 |
| libavif 12-bit keyframes | 64 × 64 | 5 |
| libavif 8-bit alpha with Exif and XMP | 150 × 150 | 5 |

For each input and each storage mode, four independent owners ran in parallel, each with 12 fresh decoders. Each group exercised transfer after parse, before the last frame, destruction after two frames, cancellation after two frames, A → B → C after frames two and three, end-of-stream error and six ordinary two-frame handoffs. In an additional case the creating thread exited before the receiver decoded frame one. A separate invalid Cargo.toml parse returned the partially initialized owner for destruction after joining the creator. In a three-frame sequence the third owner only destroyed the decoder.

**Results per full run.** All 480 parallel trials, ten creator-exit trials and one failed-parse transfer completed. Frame comparisons passed. All 20 cancelled file trials produced a next-frame error. All 20 memory trials could decode the next frame despite signalling the separate token. The stop was requested by the receiver before its next call. Cancellation during an arbitrary native instruction was not tested.

Both the static release-option build and a second build with AddressSanitizer on libavif and dav1d C passed. The latter used Meson `-Db_sanitize=address`, CMake `-DCMAKE_C_FLAGS="-fsanitize=address -fno-omit-frame-pointer"`, linked libasan and ran with `ASAN_OPTIONS=detect_leaks=0`. No ASan diagnostic appeared in that run. Rust and native assembly were outside instrumentation. LeakSanitizer failed under ptrace in an earlier attempt. No leak verdict, TSan, Valgrind, ARM64 or Miri result is available. An earlier dynamic system run (pkg-config 1.3.0 and 1.5.3) passed the three small fixtures with ten rounds per owner and both inputs. It preceded the post-transfer metadata and cancellation assertions.

### Reproduction

Use a disposable checkout of the baseline. Build the private prefix using the package script and export its lib/pkgconfig directory in PKG_CONFIG_PATH with LIBAVIF_STATIC=1. Check the CMake cache for the private dav1d archive and inspect the test executable with ldd. Extract the matching libavif archive beside the checkout. Generate both larger inputs from the checkout root.

```sh
for size in 640x360 1920x1080; do
    ffmpeg -v error -f lavfi -i "testsrc2=size=${size}:rate=5" -frames:v 4 \
        -c:v libaom-av1 -cpu-used 8 -threads 4 -pix_fmt yuv420p10le -f avif "../$size.avif"
done
data=../libavif-1.3.0/tests/data
export CASES="../640x360.avif:../1920x1080.avif:tests/fixtures/decode/cycle.avifs:$data/colors-animated-12bpc-keyframes-0-2-3.avif:$data/colors-animated-8bpc-alpha-exif-xmp.avif"
```

Append the diagnostic listing below to the temporary copy of src/formats/avif.rs and run `cargo +1.92.0 test --lib --locked audit_transfer -- --nocapture`. The test uses exposed pointer provenance. Each integer is consumed once after the previous owner relinquishes access. Never expose these helpers as a safe transfer API. Do not ship the temporary checkout.

## Safety invariants

1. Publish one owner only at a completed call boundary. Serialize all reads, source switches, conversions, error cleanup and destruction.
2. Keep the registered allocation valid under Rust's ownership and pointer rules through final native cleanup. Prove the first-field cast and exclusive, nonrecursive callback access. Keep output memory valid for its documented borrowing interval.
3. Keep every codec reference, allocator, transform and release callback valid on the destination thread. No asynchronous operation may touch expired Rust storage. Keep native borrows inside their documented lifetimes.
4. Retain exactly one destruction obligation on success, failure, eviction and cancellation. Suppress panics across the C boundary. Require safe independent contexts, including simultaneous first use.
5. Preserve the original input identity and provide a live cancellation authority through promotion. Charge descriptors, retained compressed bytes and native reference frames against explicit resource limits.

## Limitations and unresolved questions

The source review found no concrete native affinity obstacle in the default one-thread path. A public guarantee for caller changes across every covered function remains outstanding. The original callback concerns are addressed in the worker-local correction above. Any future transfer still needs a separate review. Inputs with changing files, forced allocation failures, a truncated AV1 payload during handoff, custom callbacks, alternate allocators and all SIMD variants were not exhaustively exercised. Thread-local scratch on an individual call could be harmless. Retaining its address across calls would be a blocker. Neither matching pixels nor ASan can settle this distinction for all executions.

## Recommendation

Keep the current replay path pending a written upstream contract or a narrowly maintained implementation proof. A future restricted experiment could use a private build marker emitted only by a controlled source build verifying both hashes, generated headers, archive provenance and codec options. Check the actual selected backend and single-thread settings before opening any codec. Reject unsupported builds for live transfer and use replay there. A version string alone cannot enforce those constraints. Obtain a Rust ownership review before drafting a SAFETY justification.

## Re-audit requirements

Repeat the review after changes to either source pin, ABI, downstream patches, target, thread count, codec selection, assembly, allocator, logging, conversion libraries, callback persistence, binding generation, I/O storage, ownership, cancellation or replay logic. Recheck all three destruction sites, including eviction and shutdown. Exercise a finite loop and transferred cancellation with the real pool before adoption.

## References

The source links above use the audited release tags. The commit IDs and archive digests identify the exact trees. Additional references include the [libavif overview](https://github.com/AOMediaCodec/libavif/blob/v1.3.0/README.md), [dav1d project overview](https://github.com/videolan/dav1d/blob/1.5.3/README.md), [Rust Send contract](https://doc.rust-lang.org/std/marker/trait.Send.html), [Rust pointer provenance](https://doc.rust-lang.org/std/ptr/index.html#provenance) and [Rustonomicon FFI callbacks](https://doc.rust-lang.org/nomicon/ffi.html#asynchronous-callbacks). The Rust wrapper link is comparative evidence only.

## Temporary probe listing

```rust
#[cfg(test)]
fn probe_open(input: Input, invalid: bool) -> Decoder {
    // SAFETY: libavif owns its decoder and image. Decoder keeps the input
    // allocation alive and all calls are serialized on the worker.
    unsafe {
        if avifCodecName(AVIF_CODEC_CHOICE_DAV1D, AVIF_CODEC_FLAG_CAN_DECODE).is_null() {
            panic!();
        }

        let d = NonNull::new(avifDecoderCreate()).unwrap();
        let mut owner = Decoder(
            d,
            Box::new(RangeReader {
                io: avifIO {
                    read: Some(read_range),
                    sizeHint: input.len(),
                    ..avifIO::default()
                },
                reader: input.cursor(),
                buffer: Vec::new(),
            }),
        );
        let ptr = d.as_ptr();
        (*ptr).codecChoice = AVIF_CODEC_CHOICE_DAV1D;
        // Without a destroy callback the caller owns the I/O object.
        avifDecoderSetIO(ptr, std::ptr::from_mut(&mut *owner.1).cast());
        if invalid {
            assert_ne!(avifDecoderParse(ptr), AVIF_RESULT_OK);
            return owner;
        }
        check(avifDecoderParse(ptr)).unwrap();
        if (*ptr).imageSequenceTrackPresent != 0 && (*ptr).imageCount == 1 {
            check(avifDecoderSetSource(ptr, AVIF_DECODER_SOURCE_TRACKS)).unwrap();
        }
        owner
    }
}
#[cfg(test)]
mod audit {
    use super::*;
    use crate::media::input::Cancel;
    use std::thread;
    // Single-use raw ownership token in this diagnostic executable only.
    fn send(d: Decoder) -> usize {
        Box::into_raw(Box::new(d)) as usize
    }
    fn receive(token: usize) -> Box<Decoder> {
        unsafe { Box::from_raw(token as *mut Decoder) }
    }
    fn start(path: &str, mem: bool, invalid: bool) -> (Decoder, u32, usize, Cancel) {
        let cancel = Cancel::default();
        let bytes = std::fs::read(path).unwrap();
        let input = if mem {
            Input::Memory(bytes.into())
        } else {
            let f = std::fs::File::open(path).unwrap();
            Input::file(f, &std::fs::metadata(path).unwrap(), &cancel).unwrap()
        };
        let d = probe_open(input, invalid);
        unsafe {
            let ptr = d.0.as_ptr();
            (
                d,
                (*ptr).repetitionCount as u32,
                (*ptr).imageCount as usize,
                cancel,
            )
        }
    }
    fn compare(d: &mut Decoder, frames: &[Frame]) {
        for f in frames {
            let g = d.next_frame().unwrap();
            assert_eq!(f.delay(), g.delay());
            assert_eq!(f.buffer().dimensions(), g.buffer().dimensions());
            assert_eq!(f.buffer(), g.buffer());
        }
    }
    #[test]
    fn audit_transfer() {
        fn check<T: Send>() {}
        check::<Reader>();
        check::<Input>();
        check::<Cancel>();
        let bad = thread::spawn(|| send(start("Cargo.toml", false, true).0))
            .join()
            .unwrap();
        drop(receive(bad));
        for path in std::env::var("CASES").unwrap().split(':') {
            let (mut base, loops, n, _) = start(path, false, false);
            assert!(n >= 3);
            let pixels: Vec<_> = (0..n).map(|_| base.next_frame().unwrap()).collect();
            let expected = pixels.as_slice();
            assert_eq!(n, unsafe { (*base.0.as_ptr()).imageIndex as usize + 1 });
            println!(
                "case {path} {n} {loops} {:?}",
                expected[0].buffer().dimensions()
            );
            for mem in [true, false] {
                thread::scope(|scope| {
                    let workers: Vec<_> = (0..4)
                        .map(|_| {
                            scope.spawn(|| {
                                for round in 0..12 {
                                    let (mut d, l, k, stop) = start(path, mem, false);
                                    assert_eq!((l, k), (loops, n));
                                    let split = match round {
                                        0 => 0,
                                        1 => n - 1,
                                        _ => 2,
                                    };
                                    compare(&mut d, &expected[..split]);
                                    let t = send(d);
                                    thread::scope(|s| {
                                        s.spawn(|| {
                                            let mut d = receive(t);
                                            unsafe {
                                                assert_eq!(
                                                    (
                                                        (*d.0.as_ptr()).repetitionCount as u32,
                                                        (*d.0.as_ptr()).imageCount as usize
                                                    ),
                                                    (loops, n)
                                                );
                                            }
                                            if round == 2 {
                                                return;
                                            }
                                            if round == 10 {
                                                compare(&mut d, &expected[split..]);
                                                assert!(d.next_frame().is_err());
                                                return;
                                            }
                                            if round == 3 {
                                                stop.stop();
                                                let r = d.next_frame();
                                                assert_eq!(r.is_err(), !mem);
                                                println!("cancel {mem} {}", r.is_err());
                                                return;
                                            }
                                            if round == 4 {
                                                compare(&mut d, &expected[2..3]);
                                                let t = send(*d);
                                                thread::scope(|s| {
                                                    s.spawn(move || {
                                                        compare(&mut receive(t), &expected[3..])
                                                    });
                                                });
                                                return;
                                            }
                                            compare(&mut d, &expected[split..]);
                                        });
                                    });
                                }
                            })
                        })
                        .collect();
                    for w in workers {
                        w.join().unwrap();
                    }
                });
                let owned = path.to_owned();
                let t = thread::spawn(move || send(start(&owned, mem, false).0))
                    .join()
                    .unwrap();
                compare(&mut receive(t), &expected);
            }
        }
    }
}

```
