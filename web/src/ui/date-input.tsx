import { useCoarsePointer } from "@/core/useNarrowViewport";
import { ArrowLeft01Icon, ArrowRight01Icon, Calendar03Icon } from "@hugeicons/core-free-icons";
import { Calendar } from "@kobalte/core/calendar";
import { Show } from "solid-js";
import { Icon } from "./icon";
import { Input } from "./input";
import { Popover } from "./popover";

const localDay = (value?: string) => value ? new Date(`${value}T00:00:00`) : undefined;
const isoDay = (date: Date) => [String(date.getFullYear()).padStart(4, "0"),
  String(date.getMonth() + 1).padStart(2, "0"), String(date.getDate()).padStart(2, "0")].join("-");
const day = "grid size-7 place-items-center rounded-md text-xs hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring outline-none disabled:opacity-40";

export function DateInput(props: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  min?: string;
  max?: string;
  disabled?: boolean;
  name?: string;
}) {
  const touch = useCoarsePointer();
  const allowed = (value: string) => !value ||
    ((!props.min || value >= props.min) && (!props.max || value <= props.max));
  return (
    <div class="relative min-w-0">
      <Input type="date" name={props.name} aria-label={props.label}
        class={touch() ? "w-36 dark:scheme-dark" : "w-36 pr-7 [&::-webkit-calendar-picker-indicator]:hidden"}
        disabled={props.disabled} value={props.value} min={props.min} max={props.max}
        onChange={event => {
          const input = event.currentTarget;
          if (allowed(input.value)) props.onChange(input.value);
          else input.value = props.value;
        }}
      />
      <Show when={!touch()}>
        <Popover label={props.label} class="w-60 gap-1 p-2 text-xs"
          initialFocus='[tabindex="0"][role="button"]'
          trigger={trigger => (
            <button type="button" class={`absolute top-0 right-0 ${day}`}
              disabled={props.disabled} aria-label={`Choose ${props.label}`}
              aria-haspopup="dialog" aria-expanded={trigger.open() ? "true" : "false"}
              onClick={trigger.toggle}>
              <Icon icon={Calendar03Icon} size={15} />
            </button>
          )}>
          {close => (
            <Calendar selectionMode="single" aria-label={props.label}
              value={localDay(props.value)} minValue={localDay(props.min)} maxValue={localDay(props.max)}
              onChange={(date: Date) => {
                const value = isoDay(date);
                if (props.disabled || !allowed(value)) return;
                props.onChange(value);
                close();
              }}>
              <Calendar.Header class="mb-1 flex items-center justify-between">
                <Calendar.PrevTrigger class={day}><Icon icon={ArrowLeft01Icon} size={14} /></Calendar.PrevTrigger>
                <Calendar.Heading class="text-xs font-semibold" />
                <Calendar.NextTrigger class={day}><Icon icon={ArrowRight01Icon} size={14} /></Calendar.NextTrigger>
              </Calendar.Header>
              <Calendar.Grid class="w-full table-fixed text-center" weekDayFormat="short">
                <Calendar.GridHeader>
                  <Calendar.GridHeaderRow>
                    {weekday => <Calendar.GridHeaderCell class="h-6 text-[11px] font-medium text-muted-foreground">{weekday()}</Calendar.GridHeaderCell>}
                  </Calendar.GridHeaderRow>
                </Calendar.GridHeader>
                <Calendar.GridBody>
                  {week => (
                    <Calendar.GridBodyRow weekIndex={week()}>
                      {date => (
                        <Show when={date()} fallback={<td />}>
                          {value => (
                            <Calendar.GridBodyCell date={value()}>
                              <Calendar.GridBodyCellTrigger class={`${day} mx-auto cursor-pointer tabular-nums data-[today]:ring-1 data-[today]:ring-ring data-[selected]:bg-primary data-[selected]:text-primary-foreground aria-disabled:pointer-events-none aria-disabled:opacity-35`}>
                                {value().getDate()}
                              </Calendar.GridBodyCellTrigger>
                            </Calendar.GridBodyCell>
                          )}
                        </Show>
                      )}
                    </Calendar.GridBodyRow>
                  )}
                </Calendar.GridBody>
              </Calendar.Grid>
            </Calendar>
          )}
        </Popover>
      </Show>
    </div>
  );
}
