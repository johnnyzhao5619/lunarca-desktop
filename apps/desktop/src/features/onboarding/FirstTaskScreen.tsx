import { useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { useTranslation } from "react-i18next";
import sampleAudio from "../../../../../src-tauri/resources/samples/lunarca-sample-en.wav?url";
import { commands, events } from "../../ipc/bindings";
import { PermissionResumeBanner } from "./PermissionResumeBanner";
import { vaultErrorText } from "../../lib/vault-error";
import { VaultEditor } from "../editor/VaultEditor";
import { withEditorSaveGuard } from "../editor/editor-save-guard";
import { useProcessingQueueSelector } from "../processing/use-processing-queue";

interface FirstTaskScreenProps {
  onEnter: (note?: string) => Promise<boolean>;
  onSetup: () => void;
}

export function FirstTaskScreen({ onEnter, onSetup }: FirstTaskScreenProps) {
  const { t } = useTranslation("onboarding");
  const [suggestion, setSuggestion] = useState("");
  const [folder, setFolder] = useState("");
  const [media, setMedia] = useState<string | null>(null);
  const [sampleAvailable, setSampleAvailable] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [submission, setSubmission] = useState<{ id: string; root: string } | null>(null);
  const [movedNote, setMovedNote] = useState<string | null>(null);
  const [editorStatus, setEditorStatus] = useState("");
  const [error, setError] = useState<string | null>(null);
  const locked = useRef(false);
  const reminderPending = useRef(false);
  const task = useProcessingQueueSelector(({ items }) =>
    submission ? items.find(({ id }) => id === submission.id) : undefined,
  );
  const status = task?.status.state;
  const busy = submitting || (submission !== null &&
    status !== "done" && status !== "failed" && status !== "cancelled");
  const note = status === "done" ? movedNote ?? task?.note_rel : null;

  useEffect(() => {
    void commands.onboardingFunnelEnter("first_task_screen");
    void commands.onboardingSampleAvailable().then(setSampleAvailable);
    void commands.defaultVaultPath().then((result) => {
      if (result.status === "ok") setSuggestion(result.data.path);
    });
  }, []);

  useEffect(() => {
    const changed = events.vaultSwitched.listen(() => {
      setSubmission(null);
      setMovedNote(null);
      setError(t("first_screen.vault_changed"));
    });
    return () => void changed.then((dispose) => dispose());
  }, [t]);

  function chooseMedia(path: string) {
    setMedia(path);
    setMovedNote(null);
    setSubmission(null);
    setError(null);
  }

  useEffect(() => {
    if (busy || note) return;
    const drop = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type !== "drop" || locked.current) return;
      const [path] = payload.paths;
      if (path && payload.paths.length === 1) chooseMedia(path);
      else setError(t("first_screen.one_file"));
    });
    return () => void drop.then((dispose) => dispose());
  }, [busy, note, t]);

  async function run(action: () => Promise<void>, allowQueuedTask = false) {
    if (locked.current || (busy && !allowQueuedTask)) return;
    locked.current = true;
    setSubmitting(true);
    setError(null);
    try {
      if (!(await withEditorSaveGuard(action))) setError(t("first_screen.save_blocked"));
    } catch {
      setError(t("first_screen.action_error"));
    } finally {
      setSubmitting(false);
      locked.current = false;
    }
  }

  async function bind(path: string): Promise<string | null> {
    const current = await commands.vaultStatus();
    if (current.open && current.root === path) return current.root;
    const result = await commands.createVaultRoot(path);
    if (result.status === "error") {
      setError(vaultErrorText(result.error));
      return null;
    }
    const bound = await commands.vaultStatus();
    if (!bound.open || !bound.root) throw new Error();
    setFolder(bound.root);
    return bound.root;
  }

  async function submit() {
    const root = await bind(folder || suggestion);
    if (!root) return;
    const result = await commands.onboardingTranscribeFirst(media, root);
    if (result.status === "error") {
      setError(t("first_screen.import_error"));
      return;
    }
    setMovedNote(null);
    setSubmission({ id: result.data, root });
  }

  async function toggleCompletionReminder() {
    if (!submission || reminderPending.current || task?.notify_in_background == null) return;
    reminderPending.current = true;
    try {
      await commands.onboardingSetTaskNotification(submission.id, submission.root, !task.notify_in_background);
    } catch {
      setError(t("first_screen.action_error"));
    } finally {
      reminderPending.current = false;
    }
  }

  async function enterWorkspace() {
    const current = await commands.vaultStatus();
    if (submission && current.root !== submission.root) {
      setError(t("first_screen.vault_changed"));
      return;
    }
    if (!current.open || (folder && current.root !== folder)) {
      const target = folder || suggestion;
      if (!target) {
        await chooseFolder(true);
        return;
      }
      if (!(await bind(target))) return;
    }
    if (!(await onEnter(note ?? undefined))) setError(t("first_screen.action_error"));
  }

  async function chooseFolder(enter: boolean) {
    const picked = await commands.pickFolder(null);
    if (picked.status === "error") {
      setError(vaultErrorText(picked.error));
      return;
    }
    if (!picked.data) return;
    setSubmission(null);
    setMovedNote(null);
    setFolder(picked.data);
    if (enter && (await bind(picked.data)) && !(await onEnter())) {
      setError(t("first_screen.action_error"));
    }
  }

  const audioControls = (
    <div className="luna-first-task__document">
      <strong>{media?.split(/[/\\]/u).pop() ?? t("first_screen.sample")}</strong>
      {!media && sampleAvailable && (
        <>
          <audio controls preload="metadata" src={sampleAudio} aria-label={t("first_screen.sample")} />
          <p className="luna-onboarding__hint">{t("step.first_task.clip_credit")}</p>
        </>
      )}
      <div className="luna-first-task__row">
        <button type="button" className="luna-btn luna-btn--secondary" disabled={busy}
          onClick={() => void run(async () => {
            const picked = await commands.pickFile();
            if (picked.status === "error") throw new Error();
            if (picked.data) chooseMedia(picked.data);
          })}>
          {t("first_screen.pick_audio")}
        </button>
        {media && sampleAvailable && (
          <button type="button" className="luna-btn luna-btn--secondary" disabled={busy}
            onClick={() => void run(async () => {
              setMedia(null);
              setSubmission(null);
              setMovedNote(null);
            })}>
            {t("first_screen.use_sample")}
          </button>
        )}
      </div>
      {!note && <p role="status">{t(submission && busy ? "first_screen.processing" : "first_screen.placeholder")}</p>}
      {submission && busy && task?.notify_in_background != null && (
        <div className="luna-first-task__row">
          <button type="button" className="luna-btn luna-btn--secondary"
            aria-pressed={task.notify_in_background}
            onClick={() => void toggleCompletionReminder()}>
            {t("first_screen.completion_reminder")}
          </button>
          {task.notify_in_background && (
            <button type="button" className="luna-btn luna-btn--secondary"
              onClick={() => void commands.openPermissionSettings("notification")}>
              {t("first_screen.notification_settings")}
            </button>
          )}
        </div>
      )}
      {(status === "failed" || status === "cancelled") && (
        <p role="alert" className="luna-onboarding__error">{t("first_screen.import_error")}</p>
      )}
    </div>
  );

  return (
    <main className="luna-onboarding-viewport luna-first-task-viewport">
      <section className="luna-first-task" aria-labelledby="first-task-title">
        <header className="luna-first-task__row luna-first-task__header">
          <div>
            <h1 id="first-task-title" aria-live="polite">{t(note ? "first_screen.saved" : "title")}</h1>
            <p className="luna-onboarding__hint">{t(note ? "first_screen.open_result_hint" : "first_screen.welcome_hint")}</p>
          </div>
          <div className="luna-first-task__row">
            <button type="button" className="luna-btn luna-btn--primary" disabled={submitting}
              onClick={() => void run(enterWorkspace, true)}>{t("first_screen.continue")}</button>
            <button type="button" className="luna-btn luna-btn--secondary" onClick={onSetup}>{t("first_screen.setup")}</button>
          </div>
        </header>
        {error && <p role="alert" className="luna-onboarding__error">{error}</p>}
        <PermissionResumeBanner inline />
        {note && (
          <>
            <div className="luna-first-task__editor">
              <VaultEditor path={note} onStatus={setEditorStatus} onSavedPath={setMovedNote} />
            </div>
            {editorStatus && <p role="status">{editorStatus}</p>}
          </>
        )}
        {note ? (
          <details className="luna-first-task__other">
            <summary>{t("first_screen.recording_details")}</summary>
            {audioControls}
            <button type="button" className="luna-btn luna-btn--secondary" disabled={busy}
              onClick={() => void run(async () => {
                const current = await commands.vaultStatus();
                if (current.root !== submission?.root) throw new Error();
                const result = await commands.revealVaultPath(note);
                if (result.status === "error") setError(vaultErrorText(result.error));
              })}>
              {t("common:menu.revealInFileManager")}
            </button>
          </details>
        ) : (
          <>
            <h2>{t("first_screen.title")}</h2>
            {audioControls}
          </>
        )}
        <div className="luna-first-task__row">
          <span className="luna-first-task__folder">{t("first_screen.save_to", { path: folder || suggestion })}</span>
          <button type="button" className="luna-btn luna-btn--secondary" disabled={busy}
            onClick={() => void run(() => chooseFolder(false))}>{t("first_screen.change_folder")}</button>
        </div>
        <div className="luna-first-task__row">
          {!note && (
            <button type="button" className="luna-btn luna-btn--secondary"
              disabled={busy || !(folder || suggestion) || (!sampleAvailable && media === null)}
              onClick={() => void run(submit)}>
              {t("first_screen.transcribe")}
            </button>
          )}
          <button type="button" className="luna-btn luna-btn--secondary" disabled={busy}
            onClick={() => void run(() => chooseFolder(true))}>{t("first_screen.open_vault")}</button>
        </div>
        {!note && (
          <div className="luna-first-task__row">
            <button type="button" className="luna-btn luna-btn--secondary" disabled={busy}
              onClick={() => void run(async () => {
                const result = await commands.recordingShowAudioPreparation();
                if (result.status === "error") throw new Error();
              })}>{t("first_screen.prepare_recording")}</button>
            <span className="luna-onboarding__hint">{t("first_screen.prepare_recording_hint")}</span>
          </div>
        )}
        <details className="luna-first-task__other">
          <summary>{t("first_screen.other_tasks")}</summary>
          <div className="luna-first-task__row">
            <button type="button" className="luna-btn luna-btn--secondary" disabled={busy}
              onClick={() => void run(async () => {
                const result = await commands.popupShowInput("");
                if (result.status === "error") throw new Error();
              })}>{t("step.first_task.translate_title")}</button>
            <button type="button" className="luna-btn luna-btn--secondary" disabled={busy}
              onClick={() => void run(async () => {
                const result = await commands.voiceInputShowHud("current");
                if (result.status === "error") throw new Error();
              })}>{t("step.first_task.voice_title")}</button>
            <button type="button" className="luna-btn luna-btn--secondary" disabled={busy || !(folder || suggestion)}
              onClick={() => void run(async () => {
                if (!(await bind(folder || suggestion))) return;
                const result = await commands.recordingShowHud();
                if (result.status === "error") throw new Error();
              })}>{t("first_screen.record")}</button>
          </div>
        </details>
      </section>
    </main>
  );
}
