//! Tauri commands for the microphone, speech output and hands-free voice conversations.

use tauri::State;

use crate::{
    AppState,
    microphone::{
        MicrophoneDeviceCommandError, MicrophoneInputDeviceList, MicrophoneStatus,
        TranscriptCorrectionError,
    },
    run_cancellation::cancel_all_chats,
    speech::{SpeechCommandError, SpeechStatus, SpeechVoice},
    voice::{VoiceCommandError, VoiceConversationStatus},
};

#[tauri::command]
/// Returns bounded native microphone state without samples or device identity.
pub(crate) fn get_microphone_status(state: State<'_, AppState>) -> MicrophoneStatus {
    state.microphone.status()
}

#[tauri::command]
/// Returns bounded opaque microphone choices without opening an input or exposing native identifiers.
pub(crate) fn list_microphone_input_devices(
    state: State<'_, AppState>,
) -> Result<MicrophoneInputDeviceList, MicrophoneDeviceCommandError> {
    let list = state.microphone.list_input_devices()?;
    state
        .local_audio_preferences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remember_microphone(state.microphone.input_preference_token())
        .map_err(|_| MicrophoneDeviceCommandError::PreferenceSaveFailed)?;
    Ok(list)
}

#[tauri::command]
/// Selects and remembers one current opaque microphone token.
pub(crate) fn select_microphone_input_device(
    token: String,
    state: State<'_, AppState>,
) -> Result<MicrophoneInputDeviceList, MicrophoneDeviceCommandError> {
    let list = state.microphone.select_input_device(&token)?;
    state
        .local_audio_preferences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remember_microphone(state.microphone.input_preference_token())
        .map_err(|_| MicrophoneDeviceCommandError::PreferenceSaveFailed)?;
    Ok(list)
}

#[tauri::command]
/// Interrupts Bottie's active output, then starts session-only capture after explicit user action.
pub(crate) async fn start_microphone_capture(
    state: State<'_, AppState>,
) -> Result<MicrophoneStatus, SpeechCommandError> {
    let _voice_guard = state.voice_interaction.lock().await;
    cancel_all_chats(&state.runs).await;
    state.image_runs.cancel_active().await;
    state.speech.stop_before_microphone_capture()?;
    state.speech.set_microphone_gate(true);
    Ok(state.microphone.start())
}

#[tauri::command]
/// Stops native capture while retaining only its bounded in-memory PCM buffer.
pub(crate) fn stop_microphone_capture(state: State<'_, AppState>) -> MicrophoneStatus {
    state.speech.set_microphone_gate(false);
    state.microphone.stop()
}

#[tauri::command]
/// Discards the current native PCM buffer without persisting or forwarding it.
pub(crate) fn discard_microphone_capture(state: State<'_, AppState>) -> MicrophoneStatus {
    state.speech.set_microphone_gate(false);
    state.microphone.discard()
}

#[tauri::command]
/// Replaces one final local transcript turn in bounded session-only native memory.
pub(crate) fn correct_microphone_transcript(
    turn_index: usize,
    text: String,
    state: State<'_, AppState>,
) -> Result<MicrophoneStatus, TranscriptCorrectionError> {
    state.microphone.correct_transcript(turn_index, &text)
}

#[tauri::command]
/// Returns current local speech state without utterance text or backend detail.
pub(crate) fn get_speech_status(state: State<'_, AppState>) -> SpeechStatus {
    state.speech.status()
}

#[tauri::command]
/// Lazily lists bounded local voices without device or filesystem identity.
pub(crate) fn list_speech_voices(
    state: State<'_, AppState>,
) -> Result<Vec<SpeechVoice>, SpeechCommandError> {
    let voices = state.speech.list_voices()?;
    state
        .local_audio_preferences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remember_speech_voice(state.speech.selected_voice_preference())
        .map_err(|_| SpeechCommandError::PreferenceSaveFailed)?;
    Ok(voices)
}

#[tauri::command]
/// Selects and remembers one exact engine-provided voice through its opaque token.
pub(crate) fn select_speech_voice(
    voice_id: String,
    state: State<'_, AppState>,
) -> Result<SpeechStatus, SpeechCommandError> {
    let status = state.speech.select_voice(&voice_id)?;
    state
        .local_audio_preferences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remember_speech_voice(state.speech.selected_voice_preference())
        .map_err(|_| SpeechCommandError::PreferenceSaveFailed)?;
    Ok(status)
}

#[tauri::command]
/// Plays one bounded text payload through the selected local voice after explicit user action.
pub(crate) async fn speak_text(
    text: String,
    state: State<'_, AppState>,
) -> Result<SpeechStatus, SpeechCommandError> {
    let _voice_guard = state.voice_interaction.lock().await;
    if state.microphone.is_capturing() {
        return Err(SpeechCommandError::MicrophoneActive);
    }
    state.speech.set_microphone_gate(false);
    state.speech.speak(&text)
}

#[tauri::command]
/// Stops only Bottie's current local speech playback.
pub(crate) fn stop_speech(state: State<'_, AppState>) -> SpeechStatus {
    state.speech.stop()
}

#[tauri::command]
/// Starts the one hands-free conversation session over the selected input.
pub(crate) async fn start_voice_conversation(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    let _voice_guard = state.voice_interaction.lock().await;
    cancel_all_chats(&state.runs).await;
    state.image_runs.cancel_active().await;
    state.speech.stop_before_microphone_capture()?;
    state.speech.set_microphone_gate(true);
    state.voice_conversation.started();
    state.microphone.start_conversation();
    if state.microphone.failed() {
        state.voice_conversation.ended();
        state.speech.set_microphone_gate(false);
        return Err(VoiceCommandError::MicrophoneFailed);
    }
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Re-opens conversation capture after a spoken reply drained.
pub(crate) async fn resume_voice_listening(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    if !state.voice_conversation.is_active() {
        return Err(VoiceCommandError::NotActive);
    }
    if matches!(
        state.voice_conversation.speech_progress(),
        Some(crate::speech::streaming::SessionProgress::Buffering)
            | Some(crate::speech::streaming::SessionProgress::Speaking)
    ) {
        // Reopening capture now would both cut the reply off and let it speak over the microphone.
        return Err(VoiceCommandError::SpeechActive);
    }
    let _voice_guard = state.voice_interaction.lock().await;
    state.speech.stop_before_microphone_capture()?;
    state.speech.set_microphone_gate(true);
    state.microphone.start_conversation();
    if state.microphone.failed() {
        state.voice_conversation.ended();
        state.speech.set_microphone_gate(false);
        return Err(VoiceCommandError::MicrophoneFailed);
    }
    state.voice_conversation.listening();
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Marks the reply about to be submitted as spoken by the active conversation session.
pub(crate) fn arm_voice_reply(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    if state.microphone.is_capturing() {
        return Err(VoiceCommandError::CaptureActive);
    }
    state.voice_conversation.arm_reply()?;
    // The turn's capture is closed, so streamed chunks may speak again.
    state.speech.set_microphone_gate(false);
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Stops playback and generation, then returns to listening.
pub(crate) async fn interrupt_voice_turn(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    if !state.voice_conversation.is_active() {
        return Err(VoiceCommandError::NotActive);
    }
    let _voice_guard = state.voice_interaction.lock().await;
    // Cancel the reply before touching the engine, so a failed engine stop cannot leave the reply running.
    cancel_all_chats(&state.runs).await;
    state.voice_conversation.interrupted();
    if let Err(error) = state.speech.stop_before_microphone_capture() {
        // Without a stopped engine capture cannot reopen; ending is the only state the page can recover from.
        state.voice_conversation.ended();
        return Err(error.into());
    }
    state.speech.set_microphone_gate(true);
    state.microphone.start_conversation();
    if state.microphone.failed() {
        state.voice_conversation.ended();
        state.speech.set_microphone_gate(false);
        return Err(VoiceCommandError::MicrophoneFailed);
    }
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Ends the conversation session, stops playback, and cancels the active generation.
pub(crate) async fn end_voice_conversation(
    state: State<'_, AppState>,
) -> Result<VoiceConversationStatus, VoiceCommandError> {
    let _voice_guard = state.voice_interaction.lock().await;
    let _ = state.speech.stop();
    cancel_all_chats(&state.runs).await;
    let _ = state.microphone.stop();
    state.speech.set_microphone_gate(false);
    state.voice_conversation.ended();
    Ok(voice_conversation_status(&state))
}

#[tauri::command]
/// Returns the path-free conversation phase without observing or changing audio state.
pub(crate) fn get_voice_conversation_status(state: State<'_, AppState>) -> VoiceConversationStatus {
    voice_conversation_status(&state)
}

fn voice_conversation_status(state: &AppState) -> VoiceConversationStatus {
    state
        .voice_conversation
        .status(state.microphone.endpoint_reason())
}
