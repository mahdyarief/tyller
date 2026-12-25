# tyller-shell-integration (zlogin)
#
# zshrc.zsh normally hands ZDOTDIR back to the user, so zsh reads their own
# .zlogin directly and this file is not used. It stays for shells that reach it
# with the integration directory still in place.
#
# It is the LAST init file zsh runs before entering the prompt loop, so its
# exit status becomes `$?` for the very first prompt. Without the trailing `:`,
# users without a personal ~/.zlogin (the common case) hit a non-zero $? on
# first render — themes that condition prompt color on `%?` (robbyrussell etc.)
# show a red error indicator on a clean shell start.
{
  _tyller_zdotdir="$ZDOTDIR"
  _tyller_user_zdotdir="${TYLLER_USER_ZDOTDIR:-$HOME}"
  ZDOTDIR="$_tyller_user_zdotdir"
  [ -f "$_tyller_user_zdotdir/.zlogin" ] && source "$_tyller_user_zdotdir/.zlogin"
  ZDOTDIR="$_tyller_zdotdir"
  unset _tyller_zdotdir _tyller_user_zdotdir
}
:
