# tyller-shell-integration (zprofile)
#
# See zshenv.zsh for how ZDOTDIR is handled and the rationale on the trailing `:`.
{
  _tyller_zdotdir="$ZDOTDIR"
  _tyller_user_zdotdir="${TYLLER_USER_ZDOTDIR:-$HOME}"
  ZDOTDIR="$_tyller_user_zdotdir"
  [ -f "$_tyller_user_zdotdir/.zprofile" ] && source "$_tyller_user_zdotdir/.zprofile"
  if [[ "${ZDOTDIR-}" != "$_tyller_user_zdotdir" || -n "${TYLLER_USER_ZDOTDIR-}" ]]; then
    export TYLLER_USER_ZDOTDIR="${ZDOTDIR:-$HOME}"
  fi
  ZDOTDIR="$_tyller_zdotdir"
  unset _tyller_zdotdir _tyller_user_zdotdir
}
:
