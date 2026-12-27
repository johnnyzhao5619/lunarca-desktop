/** 一批写入做到哪了；`onCancel` 在场时这一步可以中途不做了。 */
export interface Progress {
  label: string;
  done: number;
  total: number;
  onCancel?(): void;
}

export type ReportProgress = (progress: Progress) => void;
