set -gx TYLLER_TERMINAL 1
set -l script_dir (dirname (status filename))

function fish_prompt
    printf base
end

source "$script_dir/init.fish"

set -l weird_path "/tmp/tyller
dir"
test (__tyller_urlencode_path "$weird_path") = '/tmp/tyller%0Adir'; or exit 1
test (__tyller_urlencode_path '/tmp/a b') = '/tmp/a%20b'; or exit 1

# Conda preserves the prompt installed from conf.d before wrapping it.
functions -c fish_prompt __fish_prompt_orig
function fish_prompt
    printf conda
    __fish_prompt_orig
end

__tyller_install_prompt

set -l rendered (fish_prompt)
test (string match -ra conda -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra base -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra '133;D;' -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra '133;A' -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra '133;B' -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra '7;file://' -- "$rendered" | count) -eq 1; or exit 1

# Replacements that preserve Conda's helper but do not delegate to it still
# need the post-config rewrap.
functions -e __tyller_user_prompt fish_prompt
function fish_prompt
    printf replacement
end
__tyller_install_prompt
set rendered (fish_prompt)
test (string match -ra replacement -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra '133;D;' -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra '133;A' -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra '133;B' -- "$rendered" | count) -eq 1; or exit 1
test (string match -ra '7;file://' -- "$rendered" | count) -eq 1; or exit 1

functions -e __tyller_user_prompt fish_prompt
function fish_prompt
    set -g seen_status $status
end
__tyller_install_prompt
false
fish_prompt >/dev/null
test "$seen_status" = 1; or exit 1
