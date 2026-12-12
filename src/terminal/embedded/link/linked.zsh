# Private startup file for /bin/zsh -di. Never source project or user files.
# These descriptors are separate from the PTY and closed on exec.
unset HISTFILE
zmodload zsh/system || return
sysopen -rw -o cloexec,nonblock -u _paw_fd "$ZDOTDIR/in" || return
sysopen -rw -o cloexec,nonblock -u _paw_out "$ZDOTDIR/out" || return
unset ZDOTDIR
typeset -g _paw_partial='' _paw_serial=0 _paw_target='' _paw_last=''

function _paw_report {
    local frame="$1:$_paw_serial:$PWD"
    if [[ $frame != "$_paw_last" ]]; then
        syswrite -o $_paw_out "$frame"$'\0' && _paw_last=$frame
    fi
    return 0
}

function _paw_sync {
    emulate -L zsh
    local msg chunk dest
    # Keep only the newest complete request. An empty path cancels a
    # deferred move. Neither an untrusted path nor BUFFER is evaluated.
    while sysread -i $_paw_fd -s 8192 -t 0 chunk; do
        _paw_partial+=$chunk
        while [[ $_paw_partial == *$'\0'* ]]; do
            msg=${_paw_partial%%$'\0'*}
            _paw_partial=${_paw_partial#*$'\0'}
            [[ $msg == <->:* ]] || continue
            _paw_serial=${msg%%:*}
            _paw_target=${msg#*:}
        done
    done
    if [[ -z $_paw_target ]]; then
        [[ $_paw_last == "fail:$_paw_serial:$PWD" ]] || _paw_report ok
        return 0
    fi
    if [[ $CONTEXT != start || -n $BUFFER || -n $PREBUFFER || -n $_paw_partial ||
          $PENDING != 0 || $KEYS_QUEUED_COUNT != 0 ]]; then
        _paw_report wait
        return
    fi
    dest=$_paw_target
    _paw_target=''
    if [[ "$PWD" == "$dest" ]]; then
        _paw_report ok
    elif [[ $dest == /* ]] && builtin cd -q -- "$dest" 2>/dev/null; then
        _paw_report ok
        zle reset-prompt
    else
        _paw_report fail
    fi
}

function _paw_redraw {
    [[ -z $_paw_target ]] || _paw_sync
}

zle -N _paw_sync
zle -F -w $_paw_fd _paw_sync
zle -N zle-line-init _paw_sync
zle -N zle-line-pre-redraw _paw_redraw

_paw_report ok
