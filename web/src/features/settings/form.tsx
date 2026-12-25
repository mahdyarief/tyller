import {
  commands,
  type SettingsPatch_Deserialize,
  type SettingsSnapshot_Serialize,
} from "@/core/commands";
import { useTopic } from "@/core/state";
import { toast } from "@/ui/toast";
import { createContext, type Element, Show, useContext } from "solid-js";

type SettingsForm = {
  readonly prefs: SettingsSnapshot_Serialize;
  update(
    patch: SettingsPatch_Deserialize,
    durable?: boolean,
    report?: ErrorReporter,
  ): Promise<void>;
  updateWithRevision(patch: SettingsPatch_Deserialize): Promise<number>;
  run(action: () => Promise<unknown>, report?: ErrorReporter): Promise<void>;
  submit(action: () => Promise<unknown>, report?: ErrorReporter): void;
};

const SettingsContext = createContext<SettingsForm>();

export function useSettings() {
  return useContext(SettingsContext);
}

export function describeError(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object") {
    const fields = Object.entries(error).filter(
      ([, value]) => typeof value === "string",
    );
    if (fields.length)
      return fields.map(([key, value]) => `${key}: ${value}`).join("\n");
  }
  return String(error);
}

type ErrorReporter = ((message: string) => void) | null;

async function run<T>(
  action: () => Promise<T>,
  report: ErrorReporter = (message) => toast.error(message),
) {
  try {
    return await action();
  } catch (error) {
    report?.(describeError(error));
    throw error;
  }
}

export function SettingsProvider(props: { children: Element }) {
  const topic = useTopic("settings") as {
    readonly value?: SettingsSnapshot_Serialize;
  };
  const updateWithRevision = (
    patch: SettingsPatch_Deserialize,
    durable?: boolean,
    report?: ErrorReporter,
  ) => run(() => commands.settingsUpdate(patch, durable ?? null), report);
  const actions = {
    update: async (
      patch: SettingsPatch_Deserialize,
      durable?: boolean,
      report?: ErrorReporter,
    ) => {
      await updateWithRevision(patch, durable, report);
    },
    updateWithRevision,
    run: async (action: () => Promise<unknown>, report?: ErrorReporter) => {
      await run(action, report);
    },
    submit: (action: () => Promise<unknown>, report?: ErrorReporter) =>
      void run(action, report).catch(() => {}),
  };
  return (
    <Show
      when={topic.value}
      fallback={
        <p role="status" class="text-xs text-muted-foreground">
          Loading settings…
        </p>
      }
    >
      {(prefs) => {
        // Read what `Show` saw: while a section still loads, the topic itself
        // can still answer with the empty state from before.
        const value: SettingsForm = {
          ...actions,
          get prefs() {
            return prefs();
          },
        };
        return (
          <SettingsContext value={value}>{props.children}</SettingsContext>
        );
      }}
    </Show>
  );
}

export const CARD =
  "divide-y divide-border/60 rounded-lg border border-border/60 bg-card/60";

/** One line of a card: name and help on the left, control on the right. */
export const ROW =
  "flex min-h-11 flex-wrap items-center justify-between gap-x-4 gap-y-2 px-3 py-2 max-md:gap-x-2";

/** A row of sliders, which bring their own label and value. */
export const SLIDERS =
  "flex flex-col gap-3 px-3 py-2.5 [&_input]:-my-1 [&_span]:text-xs [&_span:first-child]:font-medium [&_span:first-child]:text-foreground";

/** The buttons under a dialog's form stay in view while a long form scrolls. */
export const DIALOG_ACTIONS =
  "sticky -bottom-6 -mx-6 -mb-6 flex flex-wrap justify-end gap-2 bg-popover px-6 pt-2 pb-6";

export function SettingsError(props: { message: string }) {
  return (
    <Show when={props.message}>
      <p
        role="alert"
        class="text-[11px] break-words whitespace-pre-line text-destructive"
      >
        {props.message}
      </p>
    </Show>
  );
}

export function SectionHeader(props: {
  title: string;
  description?: string;
  action?: Element;
}) {
  return (
    <div class="flex items-start justify-between gap-4">
      <div class="flex min-w-0 flex-col gap-0.5">
        <h1 class="text-[15px] font-semibold tracking-tight">{props.title}</h1>
        <Show when={props.description}>
          <p class="text-[11px] text-muted-foreground">{props.description}</p>
        </Show>
      </div>
      {props.action}
    </div>
  );
}

/** A heading with its action, and one card of rows under it. `plain` leaves
 * out the card. */
export function SettingGroup(props: {
  title?: string;
  action?: Element;
  note?: Element;
  plain?: boolean;
  class?: string;
  children: Element;
}) {
  return (
    <section class={["flex flex-col gap-1.5", props.class]}>
      <Show when={props.title}>
        <div class="flex min-h-7 flex-wrap items-center justify-between gap-x-3 gap-y-1.5">
          <h2 class="text-xs font-semibold">{props.title}</h2>
          {props.action}
        </div>
      </Show>
      <Show when={props.note}>
        <p class="text-[11px] text-muted-foreground">{props.note}</p>
      </Show>
      <Show when={!props.plain} fallback={props.children}>
        <div class={CARD}>{props.children}</div>
      </Show>
    </section>
  );
}

/** At phone width the help goes under both, over the full width. `below` puts
 * a long value or a wide field there too. */
export function SettingRow(props: {
  label: Element;
  description?: Element;
  below?: boolean;
  children?: Element;
}) {
  return (
    <div
      class={`${ROW} max-md:grid max-md:grid-cols-[minmax(4rem,1fr)_auto] max-md:content-center max-md:gap-y-1`}
    >
      <div class="flex min-w-0 flex-1 basis-40 flex-col gap-0.5 max-md:contents">
        <span class="text-xs font-medium break-words">{props.label}</span>
        <Show when={props.description}>
          <span class="text-[11px] break-words text-muted-foreground max-md:order-1 max-md:col-span-2">
            {props.description}
          </span>
        </Show>
      </div>
      <div
        class={[
          "flex max-w-full min-w-0 items-center text-xs",
          props.below && "max-md:order-2 max-md:col-span-2",
        ]}
      >
        {props.children}
      </div>
    </div>
  );
}

/** What a switch would show, where it cannot be changed. */
export function OnOff(props: { on: boolean }) {
  return <span class="text-xs">{props.on ? "On" : "Off"}</span>;
}

export function FieldLabel(props: { children: Element }) {
  return (
    <span class="text-[11px] font-medium text-muted-foreground">
      {props.children}
    </span>
  );
}

/** A form field with its label above it. */
export function Field(props: {
  label: string;
  class?: string;
  children: Element;
}) {
  return (
    // biome-ignore lint/a11y/noLabelWithoutControl: The control is passed in as a child.
    <label class={["flex flex-col gap-1", props.class]}>
      <FieldLabel>{props.label}</FieldLabel>
      {props.children}
    </label>
  );
}
