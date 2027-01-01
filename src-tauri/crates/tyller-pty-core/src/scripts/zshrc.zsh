# tyller-shell-integration (zshrc)
#
# Emits OSC 7 (cwd) + OSC 133 A/B/C/D (prompt-start / prompt-end / pre-exec /
# command-done-with-exit-code) so the host can detect command boundaries and
# track cwd without re-parsing the prompt. `status` is a read-only special in
# zsh, so we shadow $? into `_tyller_ret`.
#
# Our own code runs under `emulate -L zsh` so user options (KSH_ARRAYS, NO_UNSET,
# ...) cannot break it; the user's files are sourced outside of it.

{
  # Opt in only on the shell host that actually has the requested entry.
  if [ "${TYLLER_TERMINFO-}" = xterm-ghostty ] && [ "${TERM-}" = xterm-256color ] &&
     command infocmp xterm-ghostty >/dev/null 2>&1; then
    export TERM=xterm-ghostty
  fi

  # Tyller's directory is still ZDOTDIR here (see zshenv.zsh). /etc/zshrc on
  # macOS derives HISTFILE from it, so move that to the user's directory.
  _tyller_zdotdir="${ZDOTDIR-}"
  _tyller_user_zdotdir="${TYLLER_USER_ZDOTDIR:-${HOME-}}"
  if [[ -n "${HISTFILE-}" && "${HISTFILE-}" == "$_tyller_zdotdir"/* ]]; then
    HISTFILE="$_tyller_user_zdotdir/${HISTFILE:t}"
  fi
  ZDOTDIR="$_tyller_user_zdotdir"
  [ -f "$_tyller_user_zdotdir/.zshrc" ] && source "$_tyller_user_zdotdir/.zshrc"
}

_tyller_zshrc_setup() {
  emulate -L zsh

  if [[ -n "${TYLLER_CLI-}" && -x "${TYLLER_CLI-}" ]]; then
    tyller() {
      command "$TYLLER_CLI" "$@"
    }
  fi

  # Re-source guard within a single shell (e.g. user runs `source $ZDOTDIR/.zshrc`).
  # This is NOT exported, so each nested zsh installs its own hooks — desired,
  # since every interactive shell needs its own prompt integration.
  if [[ -n "${__TYLLER_HOOKS_LOADED-}" ]]; then
    # Sourced again while a command runs: leave ZDOTDIR as it was found.
    if [[ -n "$_tyller_zdotdir" ]]; then export ZDOTDIR="$_tyller_zdotdir"; else unset ZDOTDIR; fi
    return 0
  fi
  __TYLLER_HOOKS_LOADED=1
  autoload -Uz add-zsh-hook 2>/dev/null

  # ZDOTDIR has two faces. While a command runs it is exported as Tyller's
  # directory, so a shell that command starts (exec zsh, a nested zsh, zsh -l)
  # reads the integration scripts again; at the prompt, in hooks and in widgets
  # it is the user's own value (or unset), so code that reads $ZDOTDIR lazily
  # finds their files. TYLLER_USER_ZDOTDIR carries the user's value to children.
  _tyller_zd_integration="$_tyller_zdotdir"
  if [[ -n "${TYLLER_USER_ZDOTDIR-}" || "${ZDOTDIR-}" != "$_tyller_user_zdotdir" ]]; then
    _tyller_zd_has_user=1
    _tyller_zd_user="${ZDOTDIR:-$_tyller_user_zdotdir}"
    export TYLLER_USER_ZDOTDIR="$_tyller_zd_user"
  else
    _tyller_zd_has_user=
    unset TYLLER_USER_ZDOTDIR
  fi

  _tyller_zdotdir_prompt() {
    emulate -L zsh
    if [[ -n "$_tyller_zd_has_user" ]]; then
      ZDOTDIR="$_tyller_zd_user"
    else
      unset ZDOTDIR
    fi
  }

  # Whether a command line starts a zsh: the first word of any list or pipeline
  # segment, after the usual wrappers, is zsh, a path to it, or $SHELL when that
  # is zsh. Pure zsh word splitting, no forks; indirect launches (a function, a
  # script, tmux) are not seen and start without the integration.
  _tyller_starts_zsh() {
    emulate -L zsh
    # Runs before every command, so a pasted script must not cost anything: only
    # a bounded prefix is looked at, and only when a word that could start a zsh
    # is in it at all.
    local line="${1[1,512]}"
    [[ "$line" == *(zsh|SHELL)* || "$line" =~ '(^|[[:space:];&|({])(su|sudo|doas)([[:space:]]|$)' ]] || return 1
    local -a words
    local word prefix= command_position=1 skip= segments=0
    local login_shell="${SHELL:t}"
    words=( ${(z)line} )
    for word in "${words[@]}"; do
      if [[ -n "$skip" ]]; then skip=; continue; fi
      case "$word" in
        ';'|'&'|'&&'|'|'|'||'|'|&'|'('|')'|'{'|'}'|'!'|then|do|else|elif|if|while|until)
          command_position=1; prefix=
          (( ++segments > 8 )) && return 1
          continue ;;
      esac
      [[ -n "$command_position" ]] || continue
      word="${(Q)word}"
      case "$prefix" in
        wrap)
          case "$word" in
            -zsh) return 0 ;;
            -a) skip=1; continue ;;
            -*) continue ;;
          esac
          prefix=
          ;;
        env)
          case "$word" in
            -u|-C|-S) skip=1; continue ;;
            -*|*=*) continue ;;
          esac
          prefix=
          ;;
        sudo)
          case "$word" in
            -s|-i|--shell|--login)
              [[ "$login_shell" == zsh ]] && return 0
              continue ;;
            -u|-g|-h|-p|-C|-D|-R|-T|-U|-r|-t|-c) skip=1; continue ;;
            -*|*=*) continue ;;
          esac
          prefix=
          ;;
      esac
      case "$word" in
        exec|command|builtin|nocorrect|noglob|nohup|time|coproc) prefix=wrap; continue ;;
        -|--) continue ;;
        env|*/env) prefix=env; continue ;;
        sudo|doas|*/sudo|*/doas) prefix=sudo; continue ;;
        *=*) continue ;;
        su) [[ "$login_shell" == zsh ]] && return 0 ;;
        zsh|-zsh|*/zsh|*/-zsh) return 0 ;;
        '$SHELL'|'${SHELL}') [[ "$login_shell" == zsh ]] && return 0 ;;
      esac
      command_position=
    done
    return 1
  }

  # While a command runs ZDOTDIR stays the user's, so a typed `vim $ZDOTDIR/.zshrc`
  # expands to their file. Only a command line that starts a zsh exports
  # Tyller's directory, so that shell reads the integration; the next precmd
  # puts the user's value back.
  _tyller_zdotdir_command() {
    emulate -L zsh
    _tyller_starts_zsh "${3-$1}" || return 0
    export ZDOTDIR="$_tyller_zd_integration"
  }

  # URL-encode $1 byte-wise into REPLY so multi-byte paths stay valid in the
  # `file://` URI emitted via OSC 7. `no_multibyte` forces ${s[i]} to index
  # bytes (not code points), and LC_ALL=C keeps the [a-zA-Z0-9...] class
  # single-byte. No command substitution: a fork per prompt is pure latency.
  _tyller_urlencode() {
    emulate -L zsh
    setopt localoptions no_multibyte
    local LC_ALL=C s="$1" i byte
    REPLY=
    for (( i=1; i<=${#s}; i++ )); do
      byte="${s[i]}"
      case "$byte" in
        [a-zA-Z0-9/._~-]) REPLY+="$byte" ;;
        *) printf -v byte '%%%02X' "'$byte"; REPLY+="$byte" ;;
      esac
    done
  }

  _tyller_report_cwd() {
    emulate -L zsh
    local REPLY
    if [[ "$PWD" == *[^a-zA-Z0-9/._~-]* ]]; then
      _tyller_urlencode "$PWD"
    else
      REPLY="$PWD"
    fi
    printf '\e]7;file://%s%s\e\\' "${HOST-}" "$REPLY"
  }

  # Prompt-end marker. Embedded in PS1 when nothing in the prompt carries one
  # already, so redraws (resize, reset-prompt) repeat it; the line-init hook
  # below covers prompts a framework builds itself.
  _tyller_prompt_has_end() {
    emulate -L zsh
    [[ "${PS1-}" == *$'\e]133;B'* ]]
  }

  _tyller_precmd() {
    local _tyller_ret=$?
    emulate -L zsh
    printf '\e]133;D;%s\e\\' "$_tyller_ret"
    _tyller_report_cwd
    # In block mode the host renders its own input bar, so suppress the shell
    # prompt entirely (keep only the OSC 133 B marker) and add a leading blank
    # line so frozen command blocks get vertical breathing room.
    if [[ -n "${TYLLER_BLOCKS-}" ]]; then
      # Spacing reserved for the host-drawn block header lives in the prompt
      # (the grid is WebGL, not CSS). Later prompts get two blank rows: the
      # upper one is the previous block's end gap (above its divider), the lower
      # one is this command's header row. The very first prompt has no block
      # above it, so it gets a single row (header only) to avoid a tall top gap.
      if [[ -n "${_tyller_block_seen-}" ]]; then
        _tyller_block_ps1=$'\n\n%{\e]133;B\e\\%}'
      else
        _tyller_block_ps1=$'\n%{\e]133;B\e\\%}'
      fi
      PS1="$_tyller_block_ps1"
      RPROMPT=''
    elif ! _tyller_prompt_has_end; then
      PS1="${PS1-}"$'%{\e]133;B\e\\%}'
    fi
    _tyller_end_pending=1
    _tyller_ensure_line_init
    printf '\e]133;A\e\\'
  }

  # Runs once the line editor has drawn the prompt, so it lands after whatever
  # the prompt framework (powerlevel10k, starship, ...) rebuilt in its own
  # precmd or redrew asynchronously. A second marker at the same spot is
  # harmless, a missing one holds the prompt back until the host's fallback.
  _tyller_line_init() {
    emulate -L zsh
    [[ -n "${_tyller_end_pending-}" ]] || return 0
    _tyller_end_pending=
    if [[ -n "${TYLLER_BLOCKS-}" && -n "${_tyller_block_ps1-}" && "${PS1-}" != "$_tyller_block_ps1" ]]; then
      # A framework rebuilt the prompt after our precmd (powerlevel10k runs
      # last): the host draws the input bar, so take the shell prompt back.
      PS1="$_tyller_block_ps1"
      RPROMPT=''
      zle reset-prompt
    fi
    _tyller_prompt_has_end || printf '\e]133;B\e\\'
    return 0
  }

  _tyller_ensure_line_init() {
    emulate -L zsh
    if [[ "$ZSH_VERSION" == (5.<3->*|<6->.*) ]]; then
      # The dispatcher widget is shared with every plugin that hooks line-init,
      # so only our own entry in its list means there is nothing to do.
      local -a hooks
      if [[ "${widgets[zle-line-init]-}" == user:azhw:zle-line-init ]] \
         && zstyle -g hooks zle-line-init widgets \
         && [[ -n "${(M)hooks[@]:#(<->:|)_tyller_line_init}" ]]; then
        return 0
      fi
      autoload -Uz add-zle-hook-widget
      add-zle-hook-widget line-init _tyller_line_init
    else
      # zsh < 5.3 has no hook widgets: chain the existing widget by hand.
      [[ "${widgets[zle-line-init]-}" == user:_tyller_line_init_chain ]] && return 0
      (( $+widgets[zle-line-init] )) && zle -A zle-line-init _tyller_line_init_prev
      _tyller_line_init_chain() {
        (( $+widgets[_tyller_line_init_prev] )) && zle _tyller_line_init_prev "$@"
        _tyller_line_init
      }
      zle -N zle-line-init _tyller_line_init_chain
    fi
  }

  _tyller_preexec() {
    emulate -L zsh
    # Mark that a real command ran, so the next prompt switches from one blank
    # row (first prompt, no block above) to two (end gap + header row).
    [[ -n "${TYLLER_BLOCKS-}" ]] && _tyller_block_seen=1
    local cmd="${1//[[:cntrl:]]/ }"
    printf '\e]133;C;%s\e\\' "${cmd[1,256]}"
  }

  if (( $+functions[add-zsh-hook] )); then
    add-zsh-hook precmd _tyller_precmd
    add-zsh-hook preexec _tyller_preexec
    add-zsh-hook precmd _tyller_zdotdir_prompt
    precmd_functions=(_tyller_zdotdir_prompt ${precmd_functions:#_tyller_zdotdir_prompt})
    add-zsh-hook preexec _tyller_zdotdir_command
  fi

  # With POWERLEVEL9K_TERM_SHELL_INTEGRATION powerlevel10k emits its own C and
  # D, which would repeat ours (and carry no command line). Its A and B stay:
  # they live in the prompt and survive its asynchronous redraws.
  if (( $+functions[_p9k_iterm2_precmd] )); then
    functions[_p9k_iterm2_precmd]=':'
    functions[_p9k_iterm2_preexec]=':'
  fi

  # Warp/iTerm2-style word-end navigation: zsh's default `forward-word` (M-f /
  # Option+Right) overshoots to the START of the next word; `emacs-forward-word`
  # stops at the END of the current word, which is what nearly every other shell
  # and GUI editor does. Only rebind when the binding is still the stock zsh
  # default — respects any explicit remap in the user's .zshrc.
  if (( $+widgets[emacs-forward-word] )) \
     && [[ "$(bindkey '\ef')" == '"^[f" forward-word' ]]; then
    bindkey '\ef' emacs-forward-word
  fi

  # Report the starting directory before the first prompt; the first precmd
  # emits the prompt markers. Then show the user their own ZDOTDIR, which is
  # also what zsh reads their .zlogin from.
  _tyller_report_cwd
  _tyller_zdotdir_prompt
}

_tyller_zshrc_setup
unset -f _tyller_zshrc_setup
unset _tyller_zdotdir _tyller_user_zdotdir
:
