#!/bin/bash
# Trial, never merged: the gate's 25 ownership passes, noting how long each pause of the test reader lasted.
set -u
export CARGO_TERM_COLOR=never
F=(websocket_asset_import source_audio_tap source_iso intermittent_pipe_pressure_ fifo_write_virtual_ audio_capture_adapter live_source_switch session_audio owned_pcm_silent_drain caption_contract_fixture session_chat_totals_fake_provider_rpc live_control_ fifo::windows_tests fenced_layout_join_waits_past_command_timeout_and_starting_clear warm_microphone partial_raw_fifo_bytes_refresh_full_recording_queue_liveness abandoned_live_candidate_cleanup_is_generation_and_latest_intent_fenced auxiliary_edit_uses_intent_before_scene_fence_and_cancels_retired_source_honestly abandoned_screen_stop_admission_does_not_wait_for_native_transition source_edit windows_capture_owner windows_live_ windows_source_ native_source_output_authority windows_d3d11_cfr cancelled_capture_and_pointer_failure failed_capture_retirement_signal ffmpeg_ published_ retired_stderr_generation windows_mf_probe)
[ "$1" = park ] && export W_PARK=1
P="$PWD/trial-pauses.txt"; command -v cygpath >/dev/null && P=$(cygpath -w "$P"); export W_PAUSES="$P"
cargo test -p videorc-backend --no-run || exit 9
R=rnnoise_paced_stall_recovers_microphone_and_system_without_old_history; bad=0; early=0; ok=0
for pass in $(seq ${PASSES:-25}); do
  rm -f trial-pauses.txt; cargo test -p videorc-backend -- "${F[@]}" > trial-out.txt 2>&1; c=$?
  [ -s trial-pauses.txt ] || { echo "no pauses noted"; tail -30 trial-out.txt; exit 9; }
  e=$(grep -c '^EARLY' trial-pauses.txt); early=$((early + e)); [ $c = 0 ] || bad=$((bad + 1))
  grep -q "$R ... ok" trial-out.txt && ok=$((ok + 1))
  echo "pass $pass exit=$c pauses=$(grep -c . trial-pauses.txt) early=$e $(grep -oE 'finished in [0-9.]+s' trial-out.txt | sort -k3 -n | tail -1)"
  grep '^EARLY' trial-pauses.txt; grep "$R" trial-pauses.txt | sed 's/^/  rnnoise: /'
  grep -E '\.\.\. FAILED|panicked at|assertion' trial-out.txt | cut -c1-240
done
echo "== end $1: rnnoise ok=$ok, red passes=$bad, early pauses=$early"
[ "$1" = park ] || [ "$bad$early" = 00 ]
