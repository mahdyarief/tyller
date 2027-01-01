# tyller-shell-integration (bashrc)
#
# Differences vs zsh integration:
# - We emulate login-shell init manually (/etc/profile, profile files) because
#   bash ignores --rcfile when started with -l.
# - Pre-exec marker uses PS0 (bash 4.4+). On older bash (macOS default 3.2) we
#   skip it — a fragile DEBUG-trap alternative would clobber the user's own
#   traps and interact badly with debuggers.

if [ -z "${__TYLLER_HOOKS_LOADED-}" ]; then
  __TYLLER_HOOKS_LOADED=1

  # Opt in only on the shell host that actually has the requested entry.
  if [ "${TYLLER_TERMINFO-}" = xterm-ghostty ] && [ "${TERM-}" = xterm-256color ] &&
     command infocmp xterm-ghostty >/dev/null 2>&1; then
    export TERM=xterm-ghostty
  fi

  [ -f /etc/profile ] && source /etc/profile
  [ -f /etc/bashrc ] && source /etc/bashrc
  if [ -f "$HOME/.bash_profile" ]; then
    source "$HOME/.bash_profile"
  elif [ -f "$HOME/.bash_login" ]; then
    source "$HOME/.bash_login"
  elif [ -f "$HOME/.profile" ]; then
    source "$HOME/.profile"
  fi
  # .bashrc may have been sourced already by .bash_profile; sourcing again is
  # safe for idempotent rc files (the common case). If yours has side effects
  # on reload, guard with a flag.
  [ -f "$HOME/.bashrc" ] && source "$HOME/.bashrc"

  _tyller_prompt_end='\[\e]133;B\e\\\]'
  if [ "${BASH_VERSINFO[0]:-0}" -lt 4 ] \
     || { [ "${BASH_VERSINFO[0]:-0}" -eq 4 ] && [ "${BASH_VERSINFO[1]:-0}" -lt 4 ]; }; then
    unset TYLLER_BLOCKS
    _tyller_prompt_end='\[\e]133;B;terax_blocks=0\e\\\]'
  fi

  if [ -n "${TYLLER_CLI-}" ] && [ -x "${TYLLER_CLI-}" ]; then
    tyller() {
      command "$TYLLER_CLI" "$@"
    }
  fi

  # URL-encodes $1 into REPLY; no command substitution, a fork per prompt is
  # pure latency.
  _tyller_urlencode() {
    local LC_ALL=C s="$1" i c
    REPLY=
    for (( i=0; i<${#s}; i++ )); do
      c="${s:i:1}"
      case "$c" in
        [a-zA-Z0-9/._~-]) REPLY+="$c" ;;
        *) printf -v c '%%%02X' "'$c"; REPLY+="$c" ;;
      esac
    done
  }

  # Reports the prompt for the command status in $1; forks nothing.
  _tyller_report() {
    local _tyller_cwd="$PWD" REPLY
    printf '\e]133;D;%s\e\\' "$1"
    case "$_tyller_cwd" in
      *[!a-zA-Z0-9/._~-]*) _tyller_urlencode "$_tyller_cwd"; _tyller_cwd="$REPLY" ;;
    esac
    printf '\e]7;file://%s%s\e\\' "${HOSTNAME:-localhost}" "$_tyller_cwd"
    printf '\e]133;A\e\\'
  }

  # Returns the status it was called with, so the PROMPT_COMMAND entries after
  # it (starship, direnv, ...) still see the user's `$?`.
  _tyller_precmd() {
    local _tyller_ret=$?
    _tyller_report "$_tyller_ret"
    return "$_tyller_ret"
  }

  # Writes `;<command>` for the pre-exec marker, in PS0's subshell. Only a line
  # bash just saved is sent: a line kept out of history (a leading space,
  # HISTIGNORE) stays private, and a repeat ignoredups dropped looks the same.
  # The marker is then bare, as before.
  _tyller_command() {
    local HISTTIMEFORMAT= line
    line=$(builtin history 1)
    line="${line#"${line%%[0-9]*}"}"
    [ -n "$line" ] && [ "${line%%[!0-9]*}" = "${_tyller_history_next-}" ] || return 0
    line="${line#"${line%%[!0-9]*}"}"
    line="${line:2}"
    line="${line//[[:cntrl:]]/ }"
    printf ';%s' "${line:0:256}"
  }

  # Runs last in PROMPT_COMMAND, after every prompt framework (starship, ...)
  # rebuilt PS1: the prompt end goes after the prompt text, and in block mode
  # the shell prompt is suppressed for the host's input bar. Appended again
  # whenever a framework dropped it; forks nothing.
  _tyller_finish_prompt() {
    local _tyller_ret=$?
    # The number the next saved command gets; none while history is off.
    _tyller_history_next=
    [[ -o history ]] && _tyller_history_next=${HISTCMD-}
    if [ -n "${TYLLER_BLOCKS-}" ]; then
      # Host renders its own input bar: suppress the shell prompt (B marker
      # only) and reserve header/gap rows, mirroring the zsh integration.
      if [ -n "${_tyller_block_seen-}" ]; then
        PS1='\n\n\[\e]133;B\e\\\]'
      else
        PS1='\n\[\e]133;B\e\\\]'
      fi
    else
      case "${PS1-}" in
        *']133;B'*) ;;
        *) PS1="${PS1-}${_tyller_prompt_end}" ;;
      esac
    fi
    return "$_tyller_ret"
  }

  # bash 5.1 runs every element of an array PROMPT_COMMAND; older versions run
  # only element 0, where the array has to be treated as one command string.
  _tyller_pc_runs_arrays() {
    [ "${BASH_VERSINFO[0]:-0}" -gt 5 ] \
      || { [ "${BASH_VERSINFO[0]:-0}" -eq 5 ] && [ "${BASH_VERSINFO[1]:-0}" -ge 1 ]; }
  }

  # Bash versions that execute all entries also expose variable attributes
  # without a fork. Testing index 1 misses empty, single and sparse arrays.
  _tyller_pc_is_array() {
    if _tyller_pc_runs_arrays; then
      # Attribute expansion on an unset array trips nounset; restore options
      # automatically when this function returns.
      local -
      set +u
      [[ ${PROMPT_COMMAND@a} == *a* ]]
    else
      [ -n "${PROMPT_COMMAND[1]+set}" ]
    fi
  }

  # Puts _tyller_finish_prompt last in PROMPT_COMMAND, once. Called again by the
  # ble.sh hook, which restores a PROMPT_COMMAND that never saw it.
  _tyller_pc_finish_last() {
    case "${PROMPT_COMMAND[*]-}" in *_tyller_finish_prompt*) return 0 ;; esac
    if _tyller_pc_is_array; then
      if _tyller_pc_runs_arrays; then
        PROMPT_COMMAND+=(_tyller_finish_prompt)
      else
        PROMPT_COMMAND[0]="${PROMPT_COMMAND[0]-}"$'\n'"_tyller_finish_prompt"
      fi
    else
      PROMPT_COMMAND="${PROMPT_COMMAND:+$PROMPT_COMMAND$'\n'}_tyller_finish_prompt"
    fi
  }

  # ble.sh runs this from its own PRECMD hook list (see below). When a
  # PROMPT_COMMAND that still names _tyller_precmd is going to run anyway, as it
  # does for a ble.sh that attaches from the prompt, this only makes sure the
  # prompt end still runs last, so the prompt is never reported twice.
  _tyller_ble_precmd() {
    local _tyller_ret=$?
    case "${PROMPT_COMMAND[*]-}" in
      *_tyller_precmd*) ;;
      *) _tyller_report "$_tyller_ret" ;;
    esac
    _tyller_pc_finish_last
    return "$_tyller_ret"
  }

  if _tyller_pc_is_array; then
    if _tyller_pc_runs_arrays; then
      _tyller_has_precmd=
      for _tyller_entry in "${PROMPT_COMMAND[@]}"; do
        # A prompt framework may wrap our old scalar in one array entry.
        case "$_tyller_entry" in
          _tyller_precmd|'_tyller_precmd;'*|_tyller_precmd$'\n'*)
            _tyller_has_precmd=1
            break
            ;;
        esac
      done
      if [ -z "$_tyller_has_precmd" ]; then
        PROMPT_COMMAND=(_tyller_precmd "${PROMPT_COMMAND[@]}")
      fi
      unset _tyller_has_precmd _tyller_entry
    else
      case "${PROMPT_COMMAND[0]-}" in
        *_tyller_precmd*) ;;
        *) PROMPT_COMMAND[0]="_tyller_precmd${PROMPT_COMMAND[0]:+;${PROMPT_COMMAND[0]}}" ;;
      esac
    fi
  else
    case "${PROMPT_COMMAND:-}" in
      *_tyller_precmd*) ;;
      *) PROMPT_COMMAND="_tyller_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}" ;;
    esac
  fi
  _tyller_pc_finish_last

  # An attached ble.sh keeps its own copy of PROMPT_COMMAND, restores it before
  # every prompt and drops what was added behind its back, so the hook above
  # is never called and the host sees one OSC 7 at startup and nothing after.
  # Its own hook list survives that; `!=` adds an entry only once.
  if [ -n "${BLE_VERSION-}" ] && declare -F blehook >/dev/null 2>&1; then
    blehook PRECMD!=_tyller_ble_precmd 2>/dev/null \
      || blehook PRECMD+=_tyller_ble_precmd 2>/dev/null
  fi

  # Pre-exec marker via PS0 (bash 4.4+). PS0 is expanded just before a command
  # runs — cleaner than a DEBUG trap, which would clobber user traps and fire
  # on every command including inside PROMPT_COMMAND.
  if [ "${BASH_VERSINFO[0]:-0}" -gt 4 ] \
     || { [ "${BASH_VERSINFO[0]:-0}" -eq 4 ] && [ "${BASH_VERSINFO[1]:-0}" -ge 4 ]; }; then
    # The marker ends with BEL: the backslash of ESC \ would escape a `$` that
    # starts the user's own PS0.
    if [ -n "${TYLLER_BLOCKS-}" ]; then
      # PS0 only expands, never executes: the arithmetic inside the array
      # subscript sets the seen flag while the unset array expands to nothing.
      PS0='\e]133;C$(_tyller_command)\a${_tyller_noop[$((_tyller_block_seen=1))]-}'"${PS0:-}"
    else
      PS0='\e]133;C$(_tyller_command)\a'"${PS0:-}"
    fi
  fi

  _tyller_precmd
fi
:
