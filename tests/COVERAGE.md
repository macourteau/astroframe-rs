# Invariant coverage map

Required by § Invariants of
[the design document](https://github.com/macourteau/astroframe-rs/blob/main/docs/design/2026-08-18-astroframe-library.md)
for the reader, I1 to I5, and by § Acceptance Criteria → Invariants of
[the write design](https://github.com/macourteau/astroframe-rs/blob/main/docs/design/2026-12-12-astroframe-write.md)
for the writer, W1 to W5. The write invariants are lettered W so they never collide with the
reader's.

Most acceptance criteria check that a particular behaviour is right. These ten are different:
they are properties the designs promise to hold **everywhere**, so a single counter-example
anywhere in the crate falsifies them. Criteria not listed here are ordinary behavioural checks
and are not owned by an invariant.

Test names are `file::test_fn`. Integration tests live in this directory; `src/…` names are
unit tests in the module they pin.

## I1 — One normalization

> Every sample from every container passes through the same primitive; no format has its own
> arithmetic.

Enforced **structurally** as well as by test: `src/normalize.rs` contains no `use` of any
format module, and the `greps` CI lane fails on one. A format cannot grow its own
arithmetic without the dependency edge becoming visible in review. Layer 2 is also a pure
function of a raw sample, the scaling and the range, so the exhaustive tests need no file.

| Criterion | Tests |
| --- | --- |
| *Exhaustive `UInt16` normalization* | `normalization::exhaustive_uint16_normalization` |
| *Exhaustive `UInt8` normalization* | `normalization::exhaustive_uint8_normalization` |
| *Cross-format bit-identity* | `pipeline::cross_format_bit_identity_uncompressed`, `pipeline::cross_format_bit_identity_zlib_shuffled`, `pipeline::cross_format_bit_identity_lz4_shuffled` |

Supporting, not owned by the invariant but load-bearing for it:
`normalization::divergence_is_pinned_not_merely_avoided` (the count of divergent levels, so a
"simplification" to a division says so in plain numbers),
`normalization::endpoints_are_exact_at_every_integer_width`,
`normalization::declared_range_endpoints_are_not_generally_exact`,
`normalization::fits_unsigned_convention_matches_the_reference_two_step_form`,
`normalization::slice_normalization_equals_per_sample`.

## I2 — Delivery does not change bits

> Streamed, chunked and whole-buffer decode produce identical output.

Enforced **structurally**: tier 2 is implemented on top of tier 3, so no second whole-image
path exists to disagree with the first. The design forbids adding one.

| Criterion | Tests |
| --- | --- |
| *Streaming equals whole-buffer, bit-for-bit* | `pipeline::streaming_equals_whole_buffer_bit_for_bit` |

Supporting: `pipeline::for_each_chunk_break_stops_delivery_and_next_image_is_still_legal`,
`pipeline::every_source_mode_decodes_the_same_bits`,
`pipeline::select_channel_decodes_the_same_bits_as_slicing_a_full_decode`,
`pipeline::a_narrowed_chunk_reports_the_file_index_and_narrowed_destination_coordinates`.

## I3 — No silent transformation

> Pixels are delivered in stored order with no geometric transform and no pedestal applied;
> nothing but normalization — including its saturation step — touches a sample value.

| Criterion | Tests |
| --- | --- |
| *Report-don't-interpret is observable* | `pipeline::report_dont_interpret_is_observable_fits`, `pipeline::report_dont_interpret_is_observable_xisf` |
| *`PEDESTAL` and XISF `offset` change no pixel* | `pipeline::pedestal_changes_no_pixel`, `pipeline::xisf_offset_changes_no_pixel` |
| *Non-finite handling is total* — the clause that actually checks the saturation step | `normalization::non_finite_handling_is_total` |

Supporting: `fits_decisions::blank_is_reported_and_no_sample_is_substituted` (a `BLANK` integer
is reported and never substituted), `fits_decisions::roworder_spellings_normalize_and_unknown_values_survive_verbatim`.

## I4 — No allocation from an *unvalidated* declared size

> Every pixel buffer is sized from validated geometry, and declared sizes are cross-checks
> only. A property block's buffers are sized from sizes cross-checked against its declared
> dimensions and capped. The one buffer that grows toward a declared length — the XML header —
> grows incrementally under a cap, never pre-sized.

Four of the rows below are criteria of
[the property-blocks design](https://github.com/macourteau/astroframe-rs/blob/main/docs/design/2026-12-12-astroframe-property-blocks.md)
that I4 owns: *Every fetch error has its class, in the stated order*, *Both caps trip, in both
directions*, *Header-only decode reads no property block*, and its *Fuzzing*, which is the
`xisf_property_blocks` lane of the row of that name. I5 owns its *Header allocation keeps its
bound* and its *Fuzzing* too.

| Criterion | Tests |
| --- | --- |
| *Adversarial suite* | `adversarial::compressed_usize_disagrees_with_geometry`, `adversarial::uncompressed_block_size_mismatch`, `adversarial::sample_block_byte_cap_exceeded` — the cases where a declared size is used as a cross-check instead of an allocation size — and the rest of the suite |
| *Every cap has a test that trips it* | `fits_caps::*`, `xml_guards::the_stored_block_cap_trips_on_a_sequential_source`, `xml_guards::the_subblock_count_cap_trips`, `xml_guards::the_zstd_declared_window_cap_trips`, `xml_guards::a_declared_header_length_above_the_cap_is_rejected_before_the_read` |
| *A decompression bomb is refused without materializing* | `bombs::a_decompression_bomb_is_refused_without_materializing` (zlib, LZ4 and the zstd declared window, with the allocation asserted) |
| *Fuzzing* | `fuzz_replay::every_seed_replays_within_the_fuzz_oracles_bound` — both seed sources, the synthetic ones and the committed corpus and crash artifacts, the `xisf_property_blocks` lane (`property_blocks_lane`) among the lanes it replays them through — and the fourteen `fuzz/fuzz_targets/*` under `cargo fuzz`: the reader's `decode_any`, `decode_alloc`, `decode_sequential`, `fits_header`, `xisf_block`, `xisf_header` and `xisf_property_blocks`, and the writer's `transcode`, `write_structured`, `write_fits_cards`, `write_xisf_text`, `write_xisf_block`, `write_lenient` and `copy_lenient`, whose oracles (`fuzz/src/write.rs`, `fuzz/src/copy_lenient.rs`) the replay runs through `write_lane` on their seeds and corpora, a directory named for no target failing it; `fuzz_option_draws::the_option_draws_reach_every_setting` for the draws they share, which reach every `WriteOptions` setting and built-in converter; the oracles' arithmetic, the fuzz caps and the input decoder in `fuzz/src/lib.rs`'s unit tests (`cargo test --manifest-path fuzz/Cargo.toml --lib`) |
| *Every fetch error has its class, in the stated order* | for blocks held in the header: `property_block_fetch::every_fetch_error_has_its_class` (one fixture per cell, in each held form), `property_block_fetch::text_that_is_not_its_encoding_is_malformed`, `property_block_fetch::adjacent_validation_steps_fail_with_the_earlier_steps_class`, `property_block_fetch::the_stored_form_is_judged_compression_then_subblocks_then_checksum`, `property_block_fetch::encoded_text_over_the_cap_is_graded_in_both_encodings`, `property_block_fetch::a_description_is_good_for_its_own_reader_only`, `property_block_fetch::checksums_gate_the_bytes`, and without the `checksum` feature `checksum_feature_off::an_over_cap_checksummed_property_block_is_unsupported`; for attached blocks, the cells only an attachment reaches: `property_block_attachments::an_attachment_inside_the_header_region_is_malformed`, `property_block_attachments::an_attachment_past_the_end_of_the_source_is_malformed` (a known source length, and the source ending inside the block), `property_block_attachments::the_forward_only_rule` (behind a sequential cursor), `property_block_attachments::reaching_an_attachment_past_the_skipped_block_cap_is_limit_exceeded`, `property_block_attachments::a_failing_source_is_io`, the pairs `property_block_attachments::adjacent_validation_steps_fail_with_the_earlier_steps_class` (3-4, 4-5, 5-6, 6-7) and `property_block_attachments::the_file_decides_every_step_before_the_source`, and the checksum cells in the attachment form in `property_block_fetch::checksums_gate_the_bytes` |
| *Both caps trip, in both directions* | `property_block_fetch::the_per_block_cap_trips_in_both_directions`, `property_block_fetch::the_image_caps_do_not_govern_a_property_block`, `property_block_fetch::the_total_trips_across_repeated_fetches_of_one_block`, `property_block_fetch::the_total_trips_across_fetches_through_references`, `property_block_fetch::the_total_counts_a_fetch_that_failed_after_admission`, `property_block_fetch::a_fetch_refused_before_admission_charges_nothing`, and the allocation half, `property_block_alloc::a_property_block_fetch_allocates_what_limits_states` through its shapes `a_refused_fetch_allocates_no_block_buffer`, `an_uncompressed_fetch_allocates_one_buffer`, `a_shuffled_fetch_allocates_at_most_three_buffers_and_keeps_none` and `an_attached_fetch_allocates_its_stored_buffer_or_nothing`; for attached blocks, `property_block_attachments::a_refusal_by_the_source_charges_nothing` |
| *Header-only decode reads no property block* | `property_blocks::header_only_decode_reads_no_property_block` (a read-recording source, sequential and seekable, over a unit carrying an attached, an inline and an embedded property block), `property_blocks::a_prefix_cut_off_before_its_property_blocks_reports_a_complete_header`, and the fetch of an attached block from that prefix, `property_block_attachments::an_attached_block_of_a_unit_truncated_after_its_header_is_malformed` |

The stored-block cap closes I4's one remaining hole — a declared `attachment:pos:size` that
becomes an allocation — so it is deliberately tested on a **sequential** source, the shape with
no file length to fall back on.

> **On the names in this file.** Most entries read `file::name` and select with
> `cargo test name`. Some do not: `tests/header_alloc.rs`, `tests/bombs.rs`,
> `tests/peak_memory.rs`, `tests/property_block_alloc.rs` and `tests/fuzz_replay.rs` install a `#[global_allocator]` and measure
> the whole process, so each holds **one** measuring `#[test]` that calls its shapes as plain
> functions — the harness runs tests in parallel, and two of these racing on one counter
> measure each other. An entry naming such a shape names a function, not a selectable test;
> run its file's measuring test instead. (`tests/fuzz_replay.rs` also holds
> `seed_the_fuzz_corpus`, which is `#[ignore]`d and so never races the measurement.)

## I5 — Malformed input errors, never aborts

> No input, however hostile, causes a panic, a hang, or unbounded allocation.

| Criterion | Tests |
| --- | --- |
| *Adversarial suite* | `adversarial::*`, each asserting the error class **and** that no value is returned alongside it |
| *Caller misuse is an error, not a panic* | `fits_declines::a_wrong_sized_destination_is_invalid_request`, `fits_declines::select_channel_beyond_the_channel_count_is_invalid_request`, `fits_declines::select_channel_where_the_channel_count_is_none_is_invalid_request`, `fits_declines::set_bounds_after_the_pixel_phase_is_invalid_request`, `fits_declines::read_samples_into_with_a_mismatched_variant_is_invalid_request`, `pipeline::a_typed_slice_receives_the_native_samples`, `fits_declines::a_second_set_bounds_and_a_second_select_channel_are_last_wins`, `fits_declines::an_invalid_second_set_bounds_leaves_the_first_range_in_force` |
| *The XML guards* | `xml_guards::*`, including `quick_xml_resolves_only_the_five_predefined_entities_and_does_not_recurse`, which pins a property of the *dependency* rather than of this crate |
| *Fuzzing* | as I4 |
| *Header allocation keeps its bound* | `header_alloc::header_parsing_stays_within_the_fuzz_oracles_allocation_bound`, through its shapes `the_smallest_block_valued_element_repeated`, `one_large_inline_block_reached_through_many_references` and `a_full_subblocks_list_on_a_referenced_property`, each inside the oracle's bound and a per-shape ratio, and `the_header_text_is_not_kept_after_construction` |
| *the unbounded-allocation clause*, held per-shape rather than only by the fuzzer | `header_alloc::header_parsing_stays_within_the_fuzz_oracles_allocation_bound` — every multiplying header shape and three two-multiplier growth grids, each asserting the fuzz oracle's own bound **and** a per-shape ratio, because the bound's fixed 8 MiB term admits a hundredfold multiple at the input sizes these shapes reach |

The **hang** clause is the one a fuzzer covers worst: a libFuzzer run reports a hang only as a
timeout, and fuzz inputs are finite by construction, so an unbounded skip over a pipe is held by
the HDU-traversal cap and its test (`fits_caps::hdus_per_advance_cap_trips`) rather than by the
fuzzer. `src/fits/cards.rs`'s `hostile_lengths_error_rather_than_panic` sweeps every prefix
length of a header region for the same reason.

This section used to claim the hang clause was one **no test can reach**. That was wrong, and
believing it is part of why the defect survived: a `zlib` stream ending before its declared size
hung on an 80-byte file, and
`adversarial::zlib_stream_ending_before_the_geometry_implied_size` reaches it in microseconds.
A hang is reachable by a test exactly when some loop can fail to make progress — which is a
property to assert about the loop, not a hazard to characterize as untestable.

## W1 — The writer converts no sample unless a converter is attached

> With none, every sample reaches the file as the bits supplied, in the target's byte order, or
> through the Table 11 flip and nothing else. With one, the file holds what its function
> returned for each sample.

Enforced **structurally** as well as by test: the flip is the writer's one sample mapping, fused
with the byte-order pass in `src/write/samples.rs`, and `src/write/sample_convert.rs` is the one
write file that names `Normalizer`; the `greps` CI lane fails on any other.

| Criterion | Tests |
| --- | --- |
| *Exhaustive 16-bit round trip* | `write_roundtrip_memory::fits::exhaustive_16_bit_round_trip`, `write_roundtrip_memory::xisf::exhaustive_16_bit_round_trip` |
| *The Table 11 flip is asserted on the emitted bytes* | `fits_write_decisions::bytes::the_table_11_flip_is_on_the_emitted_bytes`, `fits_write_decisions::bytes::every_format_is_stored_big_endian_as_supplied` |
| *Same-format round trip is bit-identical for every sample type* | `write_roundtrip_memory::fits::same_format_round_trip_is_bit_identical_for_every_sample_type`, `write_roundtrip_memory::xisf::same_format_round_trip_is_bit_identical_for_every_sample_type`, `write_roundtrip_memory::fits::unsigned_samples_reread_under_their_table_11_pair`, `write_roundtrip_memory::xisf::signed_samples_under_their_table_11_pair_reread_unsigned` |
| *Cross-format round trip returns the same samples, and two crossings return the same bits* | `cross_format::u8_and_the_floats_cross_bit_for_bit`, `cross_format::a_table_11_image_crosses_each_way_as_its_counterpart`, `cross_format::two_crossings_return_the_starting_type_and_bits` |
| *Every stored form decodes to the input* | `write_matrix::fits::*` and `write_matrix::xisf::*`: every unit of the sets of the write design's § Options → The test matrix, reread and compared with its input (6,480 core units, 9,072 under `libzstd`) |
| *Normalized output is the reader's normalization* | `write_conversion_reread::normalized_output_is_the_readers_normalization` |
| *Physical values are exact where the table says so, and defined elsewhere* | `write_conversion_reread::physical_values_are_exact_at_8_and_16_bits`, `write_conversion_reread::physical_values_at_32_and_64_bits_and_in_the_floats`, `write_conversion_reread::xisf::physical_values_normalize_as_the_source_does` |
| *One file names the normalizer* | the `normalizer_files` check of the `greps` job in `.github/workflows/ci.yml` |

Supporting: `write_conversion::nothing_is_applied_to_a_conversions_output`,
`write_conversion::an_image_every_converter_leaves_alone_is_written_as_supplied`,
`write_conversion::an_unsigned_result_is_stored_under_its_table_11_pair`.

## W2 — Supply does not change bytes

> Whole-image and incremental supply, in either feed order, with or without a conversion or an
> observer, produce the same file.

Enforced **structurally**: whole and incremental supply are one pipeline, differing only in
where stored-order bytes come from, so no second encoder or placement path exists to disagree.

| Criterion | Tests |
| --- | --- |
| *Supply does not change bytes* | `writer::supply_does_not_change_bytes`, `writer::supply_in_the_readers_fits_chunks_does_not_change_bytes`, `writer::supply_in_the_readers_row_interleaved_chunks_does_not_change_bytes`, `write_matrix::xisf::the_xisf_sinks_and_supplies`, and the `write_structured` fuzz target's oracle, replayed by `fuzz_replay::every_seed_replays_within_the_fuzz_oracles_bound` |
| *A conversion does not depend on how samples arrive* | `write_conversion::a_conversion_does_not_depend_on_how_samples_arrive`, `write_conversion_reread::a_conversion_does_not_depend_on_the_readers_fits_chunks`, `write_conversion_reread::a_conversion_does_not_depend_on_the_readers_row_interleaved_chunks` |
| *An observer is shown every sample once per tap and changes nothing* | `write_conversion::an_observer_is_shown_every_sample_once_per_tap_and_changes_nothing`, `write_conversion::an_observer_attached_late_is_shown_the_rest`, `write_conversion_reread::the_observers_taps_are_the_supplied_and_the_reread_samples` |

## W3 — Nothing is lost silently

> Every item supplied is written as stated, written in a form a finding names, or not written
> with a finding. An item left out because the output states the same fact elsewhere still has
> its finding, a `Note`.

| Criterion | Tests |
| --- | --- |
| *No silent loss* | `query_and_write::no_silent_loss_for_a_fits_target`, `query_and_write::no_silent_loss_for_an_xisf_target`, `query_and_write::a_negative_zero_bzero_is_never_silently_dropped`, and `query_and_write::the_comparison_rules::*`, which grade the comparator `tests/common/roundtrip.rs` holds |
| The Complete and Truthful rows of *The query and the write agree* | `common::agree::assert_query_and_write_agree` on every unit of `write_matrix`, `query_and_write`, `cross_format` and `write_departures`, and on the generated cases of `write_validation::rows::the_query_and_the_write_agree_over_generated_cases` |
| *Metadata crosses verbatim where the target holds it* | `fits_copy::a_fits_copy_crosses_everything_but_the_owned_keywords`, `cross_format::an_xisf_copy_crosses_everything_a_header_reports`, `cross_format::keyword_tuples_cross_both_copies_and_both_double_crossings`, `cross_format::xisf_to_fits_carries_samples_and_keywords_and_reports_the_rest`, `fits_write_decisions::reread::keywords_reread_as_the_same_tuples` |
| *Block values follow the table* | `write_matrix::xisf::property_blocks::block_values_follow_the_table`, `write_matrix::xisf::property_blocks::the_inline_threshold_set` |
| *A same-format copy drops nothing but the listed exceptions* | `fits_copy::a_lenient_fits_copy_of_every_moved_rule_drops_nothing`, the `copy_lenient` fuzz target's oracle (`fuzz/src/copy_lenient.rs`), replayed by `fuzz_replay::every_seed_replays_within_the_fuzz_oracles_bound`, and on real frames `corpus::write::every_frame_copies_as_its_plan_says` (`#[ignore]`d, corpus tier) |

## W4 — The query is the write, under both conformance values

> The plan a caller inspected is the plan that runs: its verdict is the outcome, its predicates
> are the report's, and its findings are the report.

Enforced **structurally**: a `Writer` can only be built from a plan, and only `plan` reads
`conformance`. The tests exist because a later change can bypass a structure.

| Criterion | Tests |
| --- | --- |
| *The query and the write agree* | `common::agree::assert_query_and_write_agree` (all four rows) over the units W3 names, `write_validation::rows::every_row_a_plan_can_raise_occurs_and_planning_is_pure` (the Pure row: two calls to `plan` give equal results) |
| *The predicates follow the table* | `write_validation::once_and_derived::the_predicates_follow_the_table`, and the unit test `src/write/plan.rs` holds for criterion 30 |
| *A refused plan touches nothing* | `writer::a_refused_plan_touches_nothing`, `writer::the_refusal_check_comes_before_the_one_image_check`, `write_validation::xisf_target::step_2b_every_opener_refuses_a_digest_and_the_same_document_writes` |
| *Findings come in the stated order, all of them, once* | `write_validation::fits_steps::every_step_in_order_on_fits`, `write_validation::xisf_steps::every_step_in_order_on_xisf`, `write_validation::xisf_target::the_findings_come_in_the_order_of_the_steps`, `write_validation::once_and_derived::a_document_scope_fault_is_reported_once`, `write_validation::once_and_derived::an_item_carries_one_finding_per_axis` |
| *`ReaderLimits` notes are true in both directions* | `write_reader_limits::every_fits_cap_is_true_in_both_directions`, `write_reader_limits::every_xisf_cap_is_true_in_both_directions`, `write_reader_limits::an_excess_a_setting_causes_is_refused_not_noted` |
| *`Lenient` writes each row and the reader reads it back* | `conformance_write::lenient_writes_each_row_and_the_reader_reads_it_back` |
| *The setting moves nothing else* | `conformance_write::the_setting_moves_nothing_else`, `write_matrix` criterion 53 on every unit whose `Strict` plan names no conformance finding |

## W5 — Caller input and sink failure error, never abort

> No description, option, converter output, sample call or sink behaviour causes a panic in this
> crate's code, a hang or a file completed with invented bytes. Attached code is outside the
> promise, and a panic in it poisons the writer.

| Criterion | Tests |
| --- | --- |
| *Writer misuse is an error, not a panic, and the writer survives it* | `write_validation::station_3::*`, one test per step of station 3, and `write_validation::station_3::station_3_reports_the_first_of_two_faults` |
| *A failing sink is `Io`, at every write site* | `writer::a_failing_sink_is_io_at_every_write_site`, `writer::a_failing_sink_is_io_at_every_write_site_under_fits_checksum`, `writer::a_sink_that_accepts_nothing_is_io`, `writer::a_failed_flush_in_finish_is_io`, and the failing-sink sweeps of `xisf_writer` |
| *Attached code that panics poisons the writer* | `write_conversion::attached_code_that_panics_poisons_the_writer`, `writer::a_panic_in_a_conversion_poisons_the_writer` |
| *Allocation from the description is fallible* | `src/write/writer.rs`'s `a_refused_allocation_is_out_of_memory`, `a_plain_buffer_too_large_for_a_vec_is_out_of_memory`, `a_reservation_too_large_to_hold_is_out_of_memory`, `an_embedded_unit_too_large_to_hold_is_out_of_memory` and `a_refused_normal_accumulation_is_out_of_memory`; `write_sizes` on `i686`; `zstd_allocation::zstd_refused_workspace_is_out_of_memory` and `zstd_allocation::a_refused_context_is_io_from_the_opener_with_the_sink_untouched` in the `libzstd` lane |
| *No caller text changes the structure of the output* | `write_caller_text::fits::no_caller_text_changes_the_structure_of_a_fits_header`, `write_caller_text::xisf::no_caller_text_changes_the_structure_of_an_xisf_header` |
| *A failed internal check is `Io`, before the bytes it protects* | `src/write/writer.rs`'s `header_reservation_is_io_before_the_seek` (`xisf-header-reservation`), `layout_convergence_is_io_before_the_header` (`xisf-layout-convergence`), `subblock_growth_is_io_before_the_block_is_placed` (`subblock-growth`) and the `position_overflow_*` tests (`position-overflow`); the messages by `the_message_says_nothing_it_must_not` in both of its modules; the `greps` lane's ban on `debug_assert` in the write modules |
| *A file never causes `InvalidRequest`* | `cross_format::a_file_never_causes_invalid_request`, and the `copy_lenient` and `transcode` fuzz oracles |
| *Fuzzing* | the seven write-side targets, `fuzz/fuzz_targets/{write_structured,write_fits_cards,write_xisf_text,write_xisf_block,write_lenient,transcode,copy_lenient}.rs`, and their corpora and crash artifacts replayed on stable by `fuzz_replay::every_seed_replays_within_the_fuzz_oracles_bound`. A panic in any of them falsifies W5 and blocks a release |

## The leniency table

The reader relaxes some rules of the two specifications on read, as the library design's
§ FITS decisions and § XISF decisions record them, and the writer's output must not need any of
them. Each row names the relaxation and the byte-level assertion that shows the writer's output
is the strict form. `conformance_write::strict_is_the_default_and_writes_nothing_the_rules_forbid`
grades every row of the four tables of § Conformance → Rules the setting moves on the written
bytes, and is cited by the row numbers of those tables, counted from 0 in each table's order.

| Target | The reader relaxes | The writer's output, asserted on bytes |
| --- | --- | --- |
| FITS | A byte outside 0x20 to 0x7E in a comment or in commentary is decoded lossily | `conformance_write::strict_is_the_default_and_writes_nothing_the_rules_forbid` (rows 6 and 7 of the first table: the bytes lack the character) and `fits_card_boundaries` (every record of the sweep parses under the Appendix A classifier) |
| FITS | An orphaned `CONTINUE` is commentary | `conformance_write::strict_is_the_default_and_writes_nothing_the_rules_forbid` (row 10: no `CONTINUE` record is written alone) and `fits_write_decisions::an_orphan_continue_that_would_continue_is_never_written` |
| FITS | A record named `COMMENT`, `HISTORY` or blank is commentary whatever follows the name | `conformance_write::strict_output_is_what_the_validators_see` (the Appendix A classifier reads each such record as commentary, with no value indicator) |
| FITS | A reserved keyword of the wrong type, an unquoted value that is not a §4.2 value, a lower-case or `=`-holding name, and a zero-led indexed counter are reported verbatim | `conformance_write::strict_is_the_default_and_writes_nothing_the_rules_forbid` (rows 0, 2, 3, 4 and 5 of the first table: no record of the name is written) |
| FITS | `BLANK` is lexed and applied to no sample; the table, random-group and tile-compression keywords mean nothing in an image HDU | `conformance_write::strict_is_the_default_and_writes_nothing_the_rules_forbid` (row 1 of the first table) |
| FITS | A `CONTINUE` chain is folded under any keyword name | `conformance_write::strict_is_the_default_and_writes_nothing_the_rules_forbid` (rows 8 and 9: a string too long for its record is left out, so the chain is written only where §4.2.1.2 allows it) and `fits_card_boundaries::a_continue_piece_and_a_hierarch_string_are_never_padded` |
| FITS | A `HIERARCH` record is read through the same fold | `fits_card_boundaries::names_in_the_hierarch_form` and `fits_card_boundaries::a_hierarch_string_and_its_record` |
| FITS | `CHECKSUM` and `DATASUM` are reported and not verified | `fits_checksum::fits_checksums_verify` (an independent checker, sharing nothing with the encoder, verifies the written sums) |
| XISF | The four reserved preamble bytes are ignored | `conformance_write::baseline::a_monolithic_file` (bytes 12 to 15 are zero) |
| XISF | `attached:` is accepted beside `attachment:`; a missing XML declaration is tolerated | `conformance_write::baseline::an_attached_pixel_block` and `conformance_write::baseline::a_monolithic_file` (the header begins `<?xml` and every block is `attachment:position:size`) |
| XISF | The header need not be a well-formed standalone document; unknown elements and attributes are ignored | `write_xml_independent::every_written_header_parses_under_an_independent_xml_parser` (an independent parser accepts the header, and every element it holds is matched against an item of the document) |
| XISF | `Metadata` may be absent | `conformance_write::baseline::the_metadata_element_with_its_mandatory_properties` |
| XISF | `colorSpace` absent is `Gray`, and the channel count is never compared with it | `conformance_write::baseline::gray_and_rgb` and `conformance_write::xisf_written::each_refused_attribute_row_refuses_every_opener` (`RGB` on one channel is refused) |
| XISF | Property identifiers, `FITSKeyword` names and values, `id` and `uuid` are reported verbatim and validated by nothing | `conformance_write::strict_is_the_default_and_writes_nothing_the_rules_forbid` (the rows of the second, third and fourth tables: the header lacks each item, or the plan is refused and no byte is written) and `conformance_write::xisf_target::a_version_1_uuid_is_refused` |
| XISF | `imageType`, `orientation` and a `Resolution` unit outside their tables are classified into an `Other` variant | `conformance_write::strict_is_the_default_and_writes_nothing_the_rules_forbid` (row 2 of the fourth table: refused) |
| XISF | §8.3 admits number forms the published schema rejects: `0x`, `0b` and `0o` forms, a sign before a prefix, `-0` for an unsigned type, surrounding blanks, the non-finite floats | `conformance_write::xisf_written::the_named_strict_cases_of_the_scalar_text_table` and `conformance_write::baseline::properties_of_every_scalar_type` (the text is written as the `value`, in the type's own grammar) |
| XISF | Blanks are stripped from embedded Base64 and Base16 before they decode; an `inline` `Image` is read | `conformance_write::needs_no_relaxation::embedded_data_is_the_alphabet_alone_and_no_image_is_inline` |

## Where the evidence is weakest

Recorded rather than left to be discovered:

- **A reported granularity is worth only what measures it.** Two rows of § Streaming's table
  were reported correctly while the decode did not honour them: a subblocked `zlib` block
  reported `Rows` and did not decode at all, and `lz4` + `subblocks` reported `Block` while
  materializing the whole block. The first was caught by asserting *pixels* beside the
  granularity (`xisf_decisions::a_subblocked_zlib_block_streams_by_rows`), the second only by
  asserting *peak memory* beside it (`peak_memory::peak_decode_memory_meets_the_stated_target`)
  — pixels alone cannot tell the two apart, because both paths produce the same bytes.
- **The allocation clause is held as *bounded*, not as *proportional*, and one shape shows the
  difference.** `<Reference>` elements can compose a distinct `CONTINUE` chain for each of 256
  images, so every image assembles a genuinely different value and no sharing applies. That
  allocates about 1.05 GB from a 2.2 MB input — inside `Images per source × Assembled keyword
  value`, so I5 holds, and far outside the fuzz oracle's proportionality bound, which is a
  stronger property this design does not promise.
  `header_alloc::composed_chains_across_distinct_images` pins it against an **absolute**
  ceiling and asserts that it *exceeds* the oracle's bound, so the record cannot go stale
  silently. § Fuzzing derives the figure and records why raising `ALLOC_MULTIPLE` to admit it
  would switch the oracle off for the repeated-assembly class: the two allocate the same
  amount and their ratios differ by at most a factor of two.

- **I5's hang clause was reachable, and a test *can* reach it.** This section previously said
  "the hang clause is the one no test can reach". A `zlib` stream that ends before the
  geometry-implied size, with stored bytes still unread behind it, spun forever: the streaming
  loop's only escape for a non-productive iteration required the *input* to be exhausted, and
  `StreamEnd` with bytes still buffered satisfies neither that nor the loop's exit condition.
  Eight compressed bytes and ten of filler are enough, on the commonest streamed codec, under
  default limits. `adversarial::zlib_stream_ending_before_the_geometry_implied_size` now covers
  it, and the general lesson is in the loop's own comment: **every iteration must either make
  progress or return**, which is a property to assert about a loop rather than a consequence to
  hope for from its exit conditions.
- **A cap the caller may raise is not a bound the code may rely on.** `Geometry::total_samples`
  saturates, so the total-samples comparison cannot be fooled — but a caller raising that cap
  to `u64::MAX` (which § The caps contemplates, and which three tests here do) let the
  saturated count flow into products that size a staging row and a destination. Those panicked
  under overflow checks and wrapped without them. The gate in `check_total_samples` now also
  requires the geometry's *byte* extent to be computable, which removes the class early —
  though not every downstream site, since two add a *file offset* on top of a geometry product
  and an offset is no factor of the geometry.
  `adversarial::a_geometry_whose_byte_extent_exceeds_u64_under_a_raised_cap` and its FITS twin
  grade **that gate** on both entry points — and this entry used to claim they graded the two
  offset sites as well, which they do not: each picks a geometry extreme enough to trip the
  gate itself, so neither ever reaches the line it was cited for. A coverage claim that names
  the wrong test is worse than a gap, because it stops anyone looking. The two offset sites are
  graded by tests of their own, one per format, and they divide on a rule worth stating: a
  **declared** offset needs its own arithmetic checked, an **observed** one is bounded by the
  bytes that produced it.
  `adversarial::a_row_offset_past_u64_is_refused_rather_than_computed` reaches the XISF site,
  where `position` comes out of a `location` attribute and a bare `+` overflowed;
  `fits_caps::a_row_offset_past_u64_is_refused_rather_than_computed` asserts that the FITS
  site, whose `data_start` is observed, is covered by the byte-extent gate rather than needing
  a check.
- **I5 was falsified by a header three integers wide, and the fuzzers could not reach it.**
  `Geometry::total_samples` multiplied three `u32` axes in `u64`, which holds only 2^64 of the
  2^96 they reach — panicking wherever overflow checks are on and wrapping elsewhere, where
  the wrap walks a hostile declaration straight through the cap meant to reject it. The
  function's own doc comment asserted the opposite ("in `u64` so a hostile declaration cannot
  overflow it"), and `fuzz/src/lib.rs` cited that comment as the reason its own oracle was
  safe. Two lessons: a comment claiming an invariant is not evidence of it, and a fuzzer is
  weak precisely where the hostile value is a *specific* large constant — `4294967295` three
  times is trivially typed and essentially unreachable by random mutation. The adversarial
  suite had cases either side of the gap (one axis overflowing `u32` at parse, a product of
  10^13 well inside `u64`) and none in the multiplicative middle.
- **The XISF path had no independent oracle for a long time, and now has the strongest one
  in the project.** Its correctness rested on the exhaustive normalization tests plus cross-format
  identity over *synthetic* fixtures — every premise this crate's own. The corpus's XISF
  variants were written by PixInsight *from* the FITS frames they came from, so
  `corpus::xisf_variants_decode_to_the_same_bits_as_the_fits_they_came_from` compares the two
  decodes over **1080 files and 41.8 billion pixels**, with the FITS side itself bit-verified
  against `fitsrs`. Three of the five sample formats come out **bit-exact**. The lesson is that
  the oracle was sitting in the corpus the whole time, unused, because nobody had noticed that
  two directories held the same pixels.
- **Derive a tolerance, then check it — never fit one.** The `uint8` bound was written `1/512`
  ("half of 256 levels") and rejected a corpus that was correct: a `UInt8` level normalizes as
  `L/255`, so half a step is `1/510`, and the measured worst falls between the two. A tolerance
  fitted to the measurement would have passed and hidden a misunderstanding of the denominator
  the crate's central contract is about.
- **The memo was per-image for a long time, while the rule said "read once".** Sharing a value
  reached through a `<Reference>` was implemented inside each reader, so "read once and shared"
  meant *once per image*: N distinct images referencing one root node still made N copies, and
  a `CONTINUE`-named record bypassed the memo entirely by being handled upstream of it. The
  cache is document-scoped now. The general lesson is that a memo's **key scope** is part of
  the claim a memo makes, and "read once" without saying once-per-what is not a claim at all.
- **One member of the class is not a copy, and no amount of sharing closes it.** A `CONTINUE`
  chain reached through many references assembles a value that genuinely is that long — a
  gigabyte from a 553 KB header. That one needed a cap (`keyword_value_bytes`), and it is why
  the class took one instance longer to close than it looked: every earlier instance was a
  copy, so this one was read as another until it was measured.
- **A green fuzz lane is not evidence the oracle holds.** The first real scheduled run
  executed about 52 million cases across all six targets at `-max_len=4194304` and found
  nothing. In the same period, hand-built inputs found four separate oracle-falsifying shapes,
  the worst allocating 3.11 GB from a one-megabyte header. The shapes need structure a mutator
  reaches slowly — a `uid` and a matching `ref`, then thousands of references to it — so
  coverage-guided fuzzing is close to blind here however long it runs. Directed inputs derived
  from *reading the code* are what found every one of them, and the fuzz corpus should carry
  them as seeds rather than waiting for the fuzzer to rediscover them.
- **The fuzz targets cannot find a decompression bomb.** They run with tightened caps, so a
  bomb never grows large enough to matter there; the zlib bomb that decoded clean was found by
  the ported adversarial corpus, not by 28 million fuzz executions.
- **The corpus tier is opt-in and never runs in CI.** `corpus::*` and
  `differential::corpus_native_samples_match_fitsrs` are `#[ignore]`d and read a directory
  named by an environment variable, because the corpus carries observatory coordinates at full
  precision and is never committed. They have run green across the whole corpus, but only on a
  maintainer's machine and only when invoked by hand — so a regression there is caught by
  whoever remembers to run it, not by a push. The property-blocks design's *Corpus tier*,
  `corpus::every_property_block_fetches_and_the_counts_hold`, is one of them: it is the only
  test that fetches property blocks PixInsight wrote, and its counts are that design's
  § Problem figures, asserted, so a corpus that grows a block-valued property fails it until
  the figures are updated.
