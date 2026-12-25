# tyller-shell-integration (zshenv)
#
# Tyller points ZDOTDIR at its integration directory so zsh reads these wrappers
# first. The user's files are sourced with ZDOTDIR switched back to their own
# directory, so `$ZDOTDIR/conf.d/*.zsh` style loaders resolve where they expect.
# A ZDOTDIR the user's .zshenv sets itself is remembered in TYLLER_USER_ZDOTDIR,
# otherwise zsh would continue with their .zshrc and skip ours.
#
# Trailing `:` is load-bearing — without it, a missing user .zshenv leaves $?=1,
# which propagates through the rest of init and ultimately into the first
# prompt's `%?` (rendering robbyrussell's `➜` red on a clean shell start).
{
  _tyller_zdotdir="$ZDOTDIR"
  _tyller_assigned="${TYLLER_USER_ZDOTDIR:-$HOME}"
  ZDOTDIR="$_tyller_assigned"
  [ -f "$_tyller_assigned/.zshenv" ] && source "$_tyller_assigned/.zshenv"
  if [[ "${ZDOTDIR-}" != "$_tyller_assigned" || -n "${TYLLER_USER_ZDOTDIR-}" ]]; then
    export TYLLER_USER_ZDOTDIR="${ZDOTDIR:-$HOME}"
  fi
  # An interactive shell goes on to our .zprofile and .zshrc; a script or
  # `zsh -c` reads nothing else, so it keeps the user's own ZDOTDIR.
  if [[ -o interactive ]]; then
    ZDOTDIR="$_tyller_zdotdir"
  elif [[ -n "${TYLLER_USER_ZDOTDIR-}" ]]; then
    ZDOTDIR="$TYLLER_USER_ZDOTDIR"
  else
    unset ZDOTDIR
  fi
  unset _tyller_zdotdir _tyller_assigned
}
:
