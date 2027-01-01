/** Reserve a position at gesture time. Reads can run concurrently while
 * delivery waits for earlier reads, including the upload they started. */
export class OrderedInput {
  private entries: { run?: () => boolean }[] = [];
  private revision = 0;
  private timer?: ReturnType<typeof setTimeout>;

  constructor(private readonly failed: () => void) {}

  get pending() {
    return this.entries.length > 0;
  }

  get generation() {
    return this.revision;
  }

  cancel() {
    this.revision++;
    clearTimeout(this.timer);
    this.entries = [];
  }

  private fail = () => {
    this.cancel();
    this.failed();
  };

  private drain() {
    while (this.entries[0]?.run) {
      const run = this.entries[0].run;
      this.entries.shift();
      if (!run()) {
        this.cancel();
        return;
      }
    }
    if (!this.pending) clearTimeout(this.timer);
  }

  after(run: () => boolean) {
    if (!this.pending) return run();
    if (this.entries.length >= 32) {
      this.fail();
      return false;
    }
    this.entries.push({ run });
    return true;
  }

  read(read: () => Promise<string | null>, deliver: (text: string) => boolean) {
    if (this.entries.length >= 32) return this.fail();
    if (!this.pending) this.timer = setTimeout(this.fail, 60_000);
    const entry: { run?: () => boolean } = {};
    this.entries.push(entry);
    void read()
      .then((text) => {
        if (!this.entries.includes(entry)) return;
        entry.run = () => !!text && deliver(text);
        this.drain();
      })
      .catch(() => {
        if (this.pending && this.entries.includes(entry)) this.fail();
      });
  }
}
