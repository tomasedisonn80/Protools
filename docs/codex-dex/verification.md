# Codex-Dex Linux verification

Candidate `99c2e017` includes implementation work for 127 of the [1,000 inventoried workflows](parity.md).
Linux regression evidence covers **127** workflow IDs. **873** inventory entries remain open.

The tests use generated sessions, audio and MIDI. Some inputs and playback paths use a simulated source or renderer.
The combined native run passed 1,960 tests and reported 11 failed checks. Each failed check passed after correction and rerun. The native desktop and CLI also rebuilt successfully. A smoke session edited under Xvfb reopened with 11 tracks and rendered a two-second 48 kHz WAV. A separate native pointer test expanded the session overview and moved the Edit lanes while keeping horizontal zoom fixed.

DX-982 has local inactive, read and writable controls for supported built-in plug-ins. Its control-surface acceptance remains open.

| Inventory ID | Workflow | Passing Linux regression |
| --- | --- | --- |
| DX-011 | Create a session from a reusable template | `saved_template_creates_independent_projects_with_routing_and_groups` |
| DX-061 | Prime selected Latch controls before starting playback | `automation_latch_prime_starts_only_prepared_sends_and_stop_clears_them` |
| DX-064 | Suspend writing for one automation type during playback | `automation_write_enable_disarms_one_type_without_interleaving_or_stopping_the_other` |
| DX-134 | Edit notes from multiple tracks in one piano roll | `moving_notes_in_one_or_more_parts_uses_each_notes_clip_identity` |
| DX-150 | Automatically thin data after a recording pass | `automation_thins_only_written_data_within_tolerance_and_one_undo` |
| DX-212 | Hear audio while scrubbing forwards and backwards | `scrub_output_reverses_two_generated_transients_without_starting_transport` · `scrubber_drag_tracks_both_directions_and_releases_while_stopped` |
| DX-240 | Set tempo by tapping an input rhythm | `the_toolbar_tap_button_measures_a_repeated_rhythm_at_the_playhead` |
| DX-241 | Draw a continuous tempo gesture in the graph | `a_pencil_curve_and_its_midpoint_remain_a_preview_until_the_handle_is_released` |
| DX-242 | Choose sampling density for drawn tempo events | `drawn_tempo_density_changes_spacing_and_keeps_end_rate_and_exterior_intact` |
| DX-243 | Drag an existing tempo point to a new location and value | `dragging_one_point_moves_its_tick_and_bpm_as_one_undoable_edit` |
| DX-244 | Copy a selected group of tempo changes to another musical position | `copied_tempo_changes_paste_at_relative_beats_and_preserve_source_and_beat_units` · `focused_tempo_graph_copies_and_pastes_at_the_edit_cursor` |
| DX-245 | Anchor a user-selected bar and beat to a specific audio sample | `two_generated_transients_stay_bound_to_their_beats_after_bundle_reopen` |
| DX-246 | Adjust a beat anchor visually while retaining neighboring anchors | `dragging_a_beat_anchor_snaps_to_the_grid_and_preserves_its_neighbors` |
| DX-247 | Create historical session checkpoints on a configurable schedule | `scheduled_checkpoints_keep_dirty_history_and_stop_when_disabled` |
| DX-248 | Configure retention for historical session backups | `numbered_session_backups_keep_the_configured_latest_versions` |
| DX-249 | Open a historical backup with the original media links intact | `opening_a_numbered_backup_reuses_original_audio_without_touching_the_project` |
| DX-284 | Draw and display an independent timeline range from the ruler | `an_unlinked_ruler_range_can_be_drawn_and_slid_two_seconds_without_moving_the_edit` |
| DX-288 | Follow track selection while vertical Zoom Toggle is active | `zoom_toggle_follows_audio_and_midi_selection_only_when_enabled` · `zoom_toggle_scrolls_a_newly_fitted_track_into_view` |
| DX-324 | Collapse folder descendants directly in the track list | `closing_a_folder_in_the_track_list_preserves_nested_disclosure_and_hidden_tracks` |
| DX-500 | Use independently stored grid settings during Zoom Toggle | `separate_zoom_grid_restores_both_grids_and_does_not_move_clips_after_reopening` · `zoom_toggle_uses_the_applied_separate_grid_preference` |
| DX-505 | Keep or disable live recording automation writes by preference | `automation_record_preference_gates_generated_record_passes_but_not_playback` |
| DX-509 | Jump backward or forward by a custom musical interval | `a_saved_two_bar_step_preserves_the_beat_across_a_tempo_change` · `back_forward_preferences_apply_the_musical_step_to_the_toolbar` |
| DX-511 | Record a momentary mute during a Touch pass | `automation_mute_touch_hold_renders_the_held_samples_and_preserves_other_events` |
| DX-512 | Arm an individual plugin parameter for live automation | `automation_armed_insert_gesture_records_and_replays_after_reopen` |
| DX-515 | Maintain a glide destination through the next automation breakpoint | `glide_hold_reaches_a_volume_target_and_leaves_later_breakpoints_exact` · `glide_hold_preserves_separate_endpoints_on_segmented_pan_lanes` |
| DX-516 | Extend the last written automation value to an endpoint when stopping | `automation_write_to_end_extends_only_the_terminal_lane_once_and_preserves_later_points` |
| DX-517 | Write the current automation value back to the pass punch point | `automation_write_back_to_punch_holds_the_current_value_from_first_write_to_invocation` |
| DX-521 | Move or copy a send with its settings and automation | `send_transfer_preserves_routing_settings_and_retargets_all_three_lanes` |
| DX-522 | Find all tracks using a bus from its route selector | `bus_selector_reveals_input_output_and_send_users_then_restores_visibility` |
| DX-523 | Copy the current main mix settings to selected sends without rewriting their lanes | `current_mix_snapshot_changes_only_selected_send_settings` |
| DX-524 | Copy main pan and mute envelopes to corresponding send lanes | `copy_to_send_replaces_pan_and_mute_curves_without_touching_level` |
| DX-525 | Protect one plugin's written automation during a new pass | `automation_protect_keeps_the_curve_playing_while_another_insert_writes` |
| DX-526 | Start a primed automation pass at a chosen punch point after preroll | `automation_latch_punch_preserves_preroll_and_writes_at_the_exact_boundary` |
| DX-528 | Merge copied automation points with the destination curve | `merge_automation_keeps_interleaved_points_and_all_audio_and_midi_clips` |
| DX-529 | Repeat automation to fill a range, including a partial final cycle | `repeat_automation_fills_complete_cycles_and_a_bounded_partial_cycle` |
| DX-530 | Detect an ambiguous or incompatible automation-type paste | `automation_type_paste_matches_the_exact_control_family_matrix` · `automation_type_paste_rejects_any_later_ambiguous_or_incompatible_row_before_editing` |
| DX-531 | Draw grid-timed periodic automation with a pencil gesture | `triangle_pattern_follows_a_musical_grid_and_commits_the_preview_in_one_edit` · `square_pattern_switches_mute_at_frame_grid_half_cycles_and_retains_the_edges` |
| DX-532 | Write send pan by moving its control during playback | `protocol_send_pan_drags_write_a_stereo_sweep_and_release_by_mode` |
| DX-533 | Extend or erase a mute event while holding its current state | `automation_mute_overwrite_holds_the_start_state_across_old_transitions` |
| DX-534 | Export a selected timeline range as a separate editable session | `range_copy_keeps_absolute_timing_alternate_playlists_and_full_linked_media` |
| DX-536 | Preserve source folder structure in a portable session copy | `portable_session_copy_keeps_duplicate_names_in_separate_source_trees` |
| DX-537 | Copy compatible audio files without re-encoding | `session_copy_keeps_compatible_ordinary_import_bytes_and_embedded_metadata` |
| DX-590 | Set a default note-on velocity for manual note insertion | `each_pencil_note_uses_the_current_insertion_velocity` |
| DX-592 | Use an independent musical grid in the MIDI editor | `the_roll_keeps_its_own_grid_when_reopened` |
| DX-593 | Select notes by pitch using the piano-roll keyboard | `piano_keys_select_all_notes_of_a_pitch_and_extend_across_adjacent_pitches` |
| DX-596 | Traverse individual MIDI notes in time with the arrow keys | `alternate_arrows_step_through_chord_tones_and_extend_selection_without_editing_notes` |
| DX-597 | Duplicate selected MIDI notes at a new pitch in one gesture | `one_octave_duplicate_gesture_preserves_the_originals_and_every_other_note_field` |
| DX-598 | Choose if playback chases notes whose onsets precede the playhead | `held_notes_are_chased_only_on_tracks_that_enable_it` |
| DX-613 | Trim several selected MIDI note releases with one edge drag | `dragging_one_selected_release_changes_only_the_selected_note_lengths` |
| DX-625 | Mark an edit selection using two scrub gestures | `scrub_then_shift_scrub_selects_the_exact_release_boundaries_in_both_directions` |
| DX-626 | Slide an independent timeline range by dragging it as a unit | `an_unlinked_ruler_range_can_be_drawn_and_slid_two_seconds_without_moving_the_edit` |
| DX-627 | Pan the timeline horizontally by dragging a timebase ruler | `middle_dragging_a_timebase_ruler_pans_without_locating_or_changing_selections` |
| DX-628 | Resize the session overview vertically | `resizing_the_session_overview_trades_vertical_space_with_the_lanes_at_the_same_zoom` |
| DX-862 | Choose session bit depth from the New Session dialog | `new_session_depth_survives_saving_and_reopening` |
| DX-863 | Create a saved session in one of several remembered locations | `saved_projects_use_selected_roots_and_keep_managed_media_there` |
| DX-866 | Choose WAV or AIFF as the format for new recorded takes | `sessions_reopen_wav_and_aiff_takes_after_moving_them_from_the_capture_folder` · `float_aiff_and_wav_take_files_checkpoint_and_split_on_whole_frames` |
| DX-867 | Record multichannel tracks as interleaved or linked mono files | `split_and_interleaved_takes_reopen_with_one_clip_and_matching_channel_routing` · `split_take_streams_distinct_channels_and_preserves_a_completed_part_on_failure` |
| DX-870 | Convert existing audio to a chosen format and depth when saving a session copy | `converting_a_session_copy_reencodes_mixed_sources_without_changing_the_original` |
| DX-871 | Include linked video files in a self-contained session copy | `a_portable_session_copy_preserves_two_same_named_movies_without_the_originals` |
| DX-872 | Save a session template into a named category that is browsable from New Session | `saved_templates_remain_browsable_in_their_categories_after_preferences_reload` |
| DX-873 | Include reusable audio, MIDI and picture in a session template | `media_template_keeps_audio_midi_and_decodable_picture_independent` |
| DX-874 | Save a session title and production credits independently of its filename | `metadata_inspector_updates_tempo_and_preserves_credits_across_save_as` |
| DX-875 | Display the session tempo range in the metadata inspector | `metadata_inspector_updates_tempo_and_preserves_credits_across_save_as` |
| DX-879 | Set the default scrollable duration of a new Edit window | `fit_can_include_a_longer_default_edit_extent` |
| DX-880 | Change the vertical pitch scale in a MIDI Notes view | `pitch_fit_resizes_rows_and_preserves_edit_targeting` |
| DX-881 | Magnify one audio track's waveform without resizing its lane | `waveform_track_zoom_keeps_lane_heights_and_global_zoom_independent` · `per_track_waveform_scale_changes_the_waveform_but_not_the_lane_height` |
| DX-882 | Match the waveform scales of all tracks to the topmost audio track | `matching_waveform_scales_follows_the_reordered_audio_tracks` · `matching_waveform_scales_uses_the_first_audio_track_in_the_scrolled_view` |
| DX-883 | Fit the whole project and reset vertical data scales in one action | `full_session_fit_resets_waveform_zoom_without_changing_horizontal_fit` |
| DX-884 | Stretch an audio clip directly from its edge with a pitch-preserving trim tool | `alt_trim_stretches_either_edge_without_changing_pitch_and_undo_restores_the_source` |
| DX-885 | Audition a clip edge while trimming it | `shift_trim_audition_commits_the_release_edge_in_one_undo_step` |
| DX-887 | Create a track directly from blank Edit or Mix space using the last track settings | `direct_creation_remembers_the_last_successful_track_settings` · `double_click_below_the_last_track_reuses_the_last_creation_settings` · `shift_double_click_right_of_the_last_strip_creates_audio_with_the_last_width` |
| DX-888 | Change track channel width with compatibility checks | `checks_alternate_playlist_audio_and_hosted_insert_before_changing_any_track` · `resizing_preserves_compatible_plugins_routes_and_send_settings` |
| DX-889 | Duplicate each selected track several times in one operation | `duplicate_repeats_each_track_in_one_undoable_operation` |
| DX-890 | Duplicate the active playlist without alternate playlists | `duplicate_copies_current_and_alternate_playlists_independently` |
| DX-891 | Duplicate a VCA member into an independent track with its effective automation | `independent_vca_duplicate_keeps_rendered_volume_and_mute` |
| DX-894 | Hold a palette swatch while selecting other tracks and clips | `a_held_swatch_can_be_reused_for_new_track_and_clip_selections` |
| DX-895 | Adjust the tint of Edit and Mix strips without changing their assigned colors | `brightness_and_saturation_repaint_both_windows_and_keep_the_track_color` |
| DX-896 | Open or close sibling and nested folders in one action | `folder_disclosure_can_scope_to_siblings_or_a_subtree` |
| DX-897 | Edit descendant clips from a closed folder's overview | `clear_from_closed_folder_edits_visible_members_and_undoes_together` · `selecting_the_folded_overview_and_clearing_edits_the_tracks_it_represents` |
| DX-898 | Select tracks that share a folder parent without selecting nested descendants | `selecting_siblings_uses_the_immediate_parent_even_with_active_edit_groups` · `track_context_menu_selects_only_siblings_of_the_clicked_track` |
| DX-900 | Save and recall a folder preset with its nested member tracks | `folder_preset_restores_nested_tracks_and_busses_with_one_undo` · `folder_preset_dialog_can_save_the_folder_alone_and_recall_it` |
| DX-902 | Save a track preset's default recall choices | `saved_recall_choices_apply_automation_and_comments_only` |
| DX-904 | Create and connect a preset-loaded receiving track from an output selector | `inserts_a_preset_aux_in_the_existing_output_path_with_one_undo` · `output_selector_inserts_an_aux_from_a_preset` |
| DX-905 | Import several track presets together as one edit | `import_presets_keeps_file_order_and_undoes_every_track_as_one_edit` · `import_track_presets_uses_the_file_picker_order` |
| DX-906 | Zoom and scroll through a narrow BPM range in the Tempo Editor | `zooming_and_panning_bpm_changes_only_vertical_graph_coordinates` |
| DX-907 | Express an authored tempo using a chosen beat note value | `reopened_tempo_shows_its_authored_dotted_quarter_rate` |
| DX-908 | Reshape a just-drawn tempo curve before committing it | `a_pencil_curve_and_its_midpoint_remain_a_preview_until_the_handle_is_released` |
| DX-909 | Scale only selected tempo events by dragging vertically | `drawing_a_tempo_selection_then_dragging_scales_only_that_group_and_undo_restores_it` |
| DX-910 | Stretch the horizontal spacing of tempo changes while retaining their BPM values | `stretching_selected_tempo_events_resizes_absolute_intervals_at_the_same_rates` |
| DX-911 | Nudge a selected group of tempo changes while preserving their spacing | `selected_tempo_nudge_uses_the_musical_increment_and_reverses_without_rate_drift` |
| DX-912 | Switch the timeline between equal musical spacing and equal sample spacing | `musical_spacing_keeps_equal_bars_equal_across_tempo_changes_and_selects_the_same_clip` |
| DX-913 | Identify the meter change that follows a shortened measure in the ruler | `the_meter_ruler_marks_a_partial_measure_and_only_that_measure` |
| DX-914 | Choose the metronome click interval for a meter change | `metronome_pulses_follow_the_explicit_subdivision_in_six_eight` |
| DX-915 | Renumber musical bars without moving any event | `renumbering_round_trips_positions_without_moving_conductor_or_clip_events` |
| DX-916 | Transpose a passage as part of inserting a key change | `diatonic_key_change_preserves_scale_degrees_chromatic_alterations_and_note_timing` |
| DX-917 | Constrain existing notes to the scale of a new key | `constraining_a_key_changes_only_chromatic_onsets_within_its_passage` |
| DX-918 | Exempt a drum or trigger track from key-change transformations | `unpitched_tracks_keep_every_note_through_both_key_change_edits_after_reopening` |
| DX-935 | Target note drawing to a chosen part in a multitrack piano roll | `the_pencil_inserts_in_its_assigned_part_over_another_parts_note` |
| DX-936 | Identify held notes and recognized chords from live MIDI input | `routed_live_keys_show_a_note_a_chord_and_unrecognized_notes_until_release` |
| DX-938 | Select sharp or flat spellings in the piano roll | `spelling_switch_renames_black_keys_without_editing_midi` |
| DX-939 | Limit visible piano-roll rows to the pitches used by displayed parts | `used_pitch_mode_removes_unused_rows_and_accepts_notes_in_a_new_row` |
| DX-940 | Color piano-roll notes by velocity | `velocity_coloring_tracks_live_velocity_edits_without_changing_track_color` |
| DX-941 | Show a piano roll's timebase and conductor rulers independently | `local_rulers_align_conductor_events_to_notes_without_changing_edit_rulers` |
| DX-942 | Adjust note quantization from the piano-roll toolbar | `toolbar_strength_scales_the_note_onset_correction` |
| DX-946 | Remove one entry from the recent session list | `removing_one_recent_survives_loading_saved_preferences` |
| DX-947 | Add supported same-rate media in its native container to a mixed-format session | `native_import_keeps_mixed_pcm_file_bytes_and_clip_playback_after_save` · `native_import_refuses_resampling_and_does_not_save_replaced_audio` |
| DX-957 | Magnify time directly from a timebase ruler | `zooming_from_a_timebase_ruler_anchors_the_click_and_fits_the_drag` |
| DX-958 | Recall the last used horizontal scale when reentering Zoom Toggle | `last_scale_reuses_a_zoomed_view_at_a_different_range` |
| DX-959 | Switch selected tracks to specified data views during Zoom Toggle | `zoom_toggle_distinguishes_notes_view_and_restores_the_midi_clip_thumbnail` · `zoom_toggle_restores_only_the_changed_track_views_after_reopening` |
| DX-960 | Collapse the edit range to an insertion after zooming to it | `zoom_toggle_uses_the_applied_range_preference` · `collapsing_the_range_keeps_the_fit_and_respects_timeline_linking` |
| DX-962 | Extend the current selection to a marker or memory location | `shift_click_on_a_ruler_marker_extends_the_selected_tracks` · `shift_click_on_a_memory_number_extends_through_the_saved_range` |
| DX-963 | Delete a different clip while preserving the active edit selection | `delete_clip_and_keep_selection_preserves_the_edit_and_undo_restores_the_clip` |
| DX-964 | Automatically number pieces made by Separate | `separated_clip_numbering_follows_the_applied_editing_preference` |
| DX-965 | Fill a gap from the previous clip or the next clip independently | `one_sided_trim_fills_a_selected_gap_from_its_chosen_clip` · `one_sided_trim_stops_when_the_source_handle_runs_out` |
| DX-966 | Clear the front clip layer or every layer in a selected range | `front_layer_clear_reveals_the_bed_while_regular_clear_removes_its_audio` · `a_range_context_menu_can_clear_the_front_or_every_clip_layer` |
| DX-967 | Compare individual, superimposed and summed waveforms before committing a crossfade | `crossfade_preview_draws_project_samples_and_sums_after_the_curves` · `crossfade_dialog_switches_views_without_an_edit_and_cancel_keeps_the_selection` |
| DX-969 | Edit a clip fade while its track displays automation | `automation_view_fade_handles_resize_and_reshape_without_editing_the_curve` |
| DX-978 | Choose the automation mode that follows a completed Write pass | `automation_write_pass_switches_only_tracks_that_wrote` |
| DX-979 | Set how quickly a released fader returns to its underlying automation | `automation_touch_release_matches_the_old_curve_over_the_configured_time` |
| DX-981 | Automatically arm newly added plugin controls for automation | `automation_auto_arm_applies_only_to_eligible_controls_in_new_inserts` |
| DX-983 | Identify which automation lanes already contain data from their selectors | `automation_selector_marks_only_lanes_with_breakpoints` |
| DX-984 | Suspend all automation playback and writing without changing track modes | `automation_suspend_renders_the_static_mix_then_restores_its_curves` · `automation_suspend_blocks_pass_writes_and_resumes_without_bridging_the_gap` |
| DX-989 | Optionally release input-only monitoring when disarming a stopped track | `disarm_can_release_only_the_stopped_tracks_input_monitor` |
| DX-991 | Indicate playback and live input using console-style monitoring labels | `console_monitor_indicator_tracks_input_mode_and_leaves_routing_alone` |
| DX-993 | Automatically create a click track in a new session | `automatic_click_preference_applies_to_new_sessions_only` · `routed_click_obeys_its_output_bus_and_mute` |
| DX-996 | Optionally clear the selection range when opening a MIDI or Score Editor | `opening_musical_editors_can_collapse_the_edit_range_without_changing_clips` |
| DX-997 | Route live MIDI monitoring to the selected Instrument track without arming it | `stopped_midi_monitoring_can_follow_unarmed_instrument_selection` |
