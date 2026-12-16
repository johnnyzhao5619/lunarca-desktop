/** 这些设置一变，日历就重取快照（可采音、可转写与否都由 Rust 按它们算）。 */
export const CALENDAR_REFRESH_SETTINGS = [
  "apps.enabled", "privacy.strict_local", "recording.input_device", "recording.capture_source",
  "provider.remote_asr_enabled", "ai.route_strategy", "ai.assignment.realtime_asr", "ai.assignment.batch_asr",
];
