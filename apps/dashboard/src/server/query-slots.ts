export type Slots = {
  acquire(signal?: AbortSignal): Promise<() => void>;
  running(): number;
  waiting(): number;
};

function abortError() {
  return new DOMException("Aborted", "AbortError");
}

export function createSlots(maxRunning: number, maxWaiting: number, busyMessage: string): Slots {
  let active = 0;
  const queue: Array<() => void> = [];

  function acquire(signal?: AbortSignal): Promise<() => void> {
    return new Promise((resolve, reject) => {
      if (signal?.aborted) return reject(abortError());
      let released = false;
      const release = () => {
        if (released) return;
        released = true;
        active--;
        queue.shift()?.();
      };
      if (active < maxRunning) {
        active++;
        return resolve(release);
      }
      if (queue.length >= maxWaiting) return reject(new Error(busyMessage));
      const grant = () => {
        signal?.removeEventListener("abort", onAbort);
        active++;
        resolve(release);
      };
      const onAbort = () => {
        const index = queue.indexOf(grant);
        if (index >= 0) queue.splice(index, 1);
        reject(abortError());
      };
      queue.push(grant);
      signal?.addEventListener("abort", onAbort, { once: true });
    });
  }

  return { acquire, running: () => active, waiting: () => queue.length };
}
