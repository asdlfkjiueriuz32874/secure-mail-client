// Verweildauer-Zeitgeber: löst erst aus, wenn eine Nachricht die volle
// Zeit angezeigt wurde. Pausiert ohne Fensterfokus (verbleibende Zeit
// bleibt erhalten), wird beim Wechsel abgebrochen.

export const READ_AFTER_MS = 3000;

export class DwellTimer {
  #remaining = 0;
  #since = 0;
  #handle: ReturnType<typeof setTimeout> | null = null;
  #armed = false;

  constructor(
    private ms: number,
    private readonly onfire: () => void,
  ) {}

  /** Neue Dauer; gilt ab dem nächsten Start. */
  setDuration(ms: number): void {
    this.ms = ms;
  }

  /** Neu beginnen; ohne Fokus pausiert starten. */
  start(focused = true): void {
    this.cancel();
    this.#armed = true;
    this.#remaining = this.ms;
    if (focused) this.resume();
  }

  pause(): void {
    if (!this.#armed || this.#handle === null) return;
    clearTimeout(this.#handle);
    this.#handle = null;
    this.#remaining = Math.max(0, this.#remaining - (Date.now() - this.#since));
  }

  resume(): void {
    if (!this.#armed || this.#handle !== null) return;
    this.#since = Date.now();
    this.#handle = setTimeout(() => {
      this.#handle = null;
      this.#armed = false;
      this.onfire();
    }, this.#remaining);
  }

  cancel(): void {
    if (this.#handle !== null) clearTimeout(this.#handle);
    this.#handle = null;
    this.#armed = false;
  }

  get running(): boolean {
    return this.#handle !== null;
  }
}
