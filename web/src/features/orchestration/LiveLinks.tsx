import { CheckIcon, StateIcon } from "@/features/github/GitHubIcons";
import { checksName, stateName } from "@/features/github/lib/words";
import { createPulls } from "@/features/github/pulls";
import { For, Show } from "solid-js";
import { LinkChip } from "./LinkChip";
import { readLink } from "./taskLinkModel";

/** Asks GitHub only while it is on screen, and keeps nothing. */
export default function LiveLinks(props: {
  links: readonly string[];
  branch?: string;
  folder: string;
}) {
  const pulls = createPulls({
    folder: () => props.folder,
    branch: () => props.branch,
    numbers: (repo) =>
      props.links.flatMap((text) => {
        const link = readLink(text, repo);
        return link.number && link.repo && pulls.isHere(link.repo) ? [link.number] : [];
      }),
  });
  const shown = () => {
    const links = props.links.map((text) => readLink(text, pulls.repo()));
    const found = pulls.ofBranch();
    const known = links.some(
      (link) => link.number === found?.number && link.repo && pulls.isHere(link.repo),
    );
    return found && !known ? [...links, readLink(`#${found.number}`, pulls.repo())] : links;
  };
  return (
    <For each={shown()} keyed={(link) => link.url ?? link.label}>
      {(link) => {
        const pull = () => {
          const { number, repo } = link();
          return number && repo && pulls.isHere(repo) ? pulls.get(number) : undefined;
        };
        const about = () => {
          const found = pull();
          return found
            ? [
                found.title,
                stateName[found.state],
                found.checks && `checks: ${checksName[found.checks].toLowerCase()}`,
              ]
                .filter(Boolean)
                .join(", ")
            : undefined;
        };
        return (
          <LinkChip link={link()} about={about()}>
            <Show when={pull()}>
              {(found) => (
                <>
                  <StateIcon state={found().state} pull size={12} />
                  <Show when={found().checks}>
                    {(state) => <CheckIcon state={state()} size={12} told />}
                  </Show>
                </>
              )}
            </Show>
          </LinkChip>
        );
      }}
    </For>
  );
}
