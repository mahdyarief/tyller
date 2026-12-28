import {
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
  Loading,
  onCleanup,
  Show,
} from "solid-js";
import { getRemoteContext, isRemoteWorkspace } from "@/core/remoteWorkspace";
import { commandRows, type InputContext } from "./commands";
import { mention, routeKey } from "./keyRouter";
import type { PathRow } from "./pathCompletion";

const List = lazy(() => import("./CompletionList"));
export type CompletionRow = ReturnType<typeof commandRows>[number] | PathRow;

export function completion(
  field: () => HTMLTextAreaElement,
  props: {
    context?: InputContext;
    draft: string;
    edit: (value: string) => void;
    phone: () => boolean;
    submit: () => void;
    readonly: boolean;
    connected: boolean;
  },
) {
  const id = createUniqueId();
  const [active, select] = createSignal(0);
  const [typed, setTyped] = createSignal<string>();
  const [files, setFiles] = createSignal<PathRow[]>([]);
  let cancel: (() => void) | undefined;
  let insert: typeof import("./pathCompletion").insertPath | undefined;
  let token: ReturnType<typeof mention>;
  let serial = 0;
  let pending = false;
  function close() {
    serial++;
    cancel?.();
    cancel = undefined;
    token = undefined;
    pending = false;
    select(0);
    setTyped(undefined);
    setFiles([]);
  }
  onCleanup(close);
  function place() {
    const scope = props.context?.place;
    if (
      !scope?.root ||
      scope.blocked ||
      (isRemoteWorkspace() && !getRemoteContext()?.grant.app)
    )
      return;
    return scope;
  }
  const rows = createMemo<CompletionRow[]>(() => {
    const text = typed();
    if (
      !text ||
      props.draft !== text ||
      !props.connected ||
      props.readonly ||
      !props.context
    )
      return [];
    if (text.startsWith("/") && !/\s/.test(text))
      return commandRows(text, props.context);
    return place() ? files() : [];
  });
  function update() {
    close();
    const input = field();
    const value = input.value;
    if (
      !props.connected ||
      props.readonly ||
      !props.context ||
      input.selectionStart !== input.selectionEnd
    )
      return;
    if (value.startsWith("/") && !/\s/.test(value)) {
      setTyped(value);
      return;
    }
    const match = mention(value, input.selectionStart);
    if (!match) return;
    const scope = place();
    if (!scope) return;
    token = match;
    setTyped(value);
    const request = serial;
    pending = true;
    void import("./pathCompletion")
      .then((module) => {
        if (serial !== request) return;
        if (!place()) return close();
        insert = module.insertPath;
        cancel = module.searchPaths(scope, match.query, id, (hits) => {
          if (serial !== request) return;
          pending = false;
          setFiles(hits);
        });
      })
      .catch(() => {
        if (request === serial) close();
      });
  }
  function choose(index: number) {
    const input = field();
    const row = rows()[index];
    if (!row || input.value !== typed() || input.readOnly) return close();
    if ("run" in row) {
      close();
      props.edit("");
      row.run();
    } else if (token && insert && place()) {
      const text = insert(input, token.start, token.end, row.path);
      close();
      props.edit(text);
      input.focus({ preventScroll: true });
    }
  }
  function navigate(key: string) {
    const length = rows().length;
    if (!length && !pending) return false;
    if (key === "Escape") close();
    else if (key === "ArrowUp" || key === "ArrowDown") {
      if (length)
        select((active() + (key === "ArrowUp" ? -1 : 1) + length) % length);
    } else if (key === "Tab" || key === "Enter") {
      if (length) choose(active());
    } else return false;
    return true;
  }
  const open = () => rows().length > 0;
  const Popup = () => (
    <Show when={open()}>
      <Loading>
        <List
          id={id}
          rows={rows()}
          active={active()}
          choose={choose}
          paths={!!rows()[0] && "path" in rows()[0]}
        />
      </Loading>
    </Show>
  );
  return {
    Popup,
    attributes: {
      get role() {
        return open() ? ("combobox" as const) : ("textbox" as const);
      },
      get "aria-expanded"() {
        return open() ? ("true" as const) : undefined;
      },
      get "aria-autocomplete"() {
        return open() ? ("list" as const) : undefined;
      },
      get "aria-controls"() {
        return open() ? id : undefined;
      },
      get "aria-activedescendant"() {
        return open() ? `${id}-${active()}` : undefined;
      },
      onInput(event: InputEvent) {
        props.edit(field().value);
        if (!event.isComposing) update();
        else close();
      },
      onCompositionStart: close,
      onCompositionEnd: update,
      onClick: update,
      onBlur: close,
      onKeyDown(event: KeyboardEvent) {
        if (
          !event.isComposing &&
          ["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)
        )
          close();
        routeKey(
          event,
          field(),
          navigate,
          props.context?.recall,
          props.phone(),
          props.submit,
        );
      },
    },
  };
}
