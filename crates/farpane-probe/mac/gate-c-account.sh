#!/bin/bash
# Run on the Mac, as root. Creates the temporary account Gate C signs in with,
# waits, then deletes it. The account is ordinary: visible and not an admin.
#
#   sudo bash gate-c-account.sh          create, wait, delete
#   sudo bash gate-c-account.sh clean    only delete one left behind

user=farpanetest
full="Farpane Gate C test (temporary)"
group=com.apple.access_screensharing
wait_seconds=900

exists() { dscl . -read "/Users/$user" >/dev/null 2>&1; }
ours() { dscl . -read "/Users/$user" RealName 2>/dev/null | grep -qF "$full"; }
allowed() { dscl . -read "/Groups/$group" 2>/dev/null | grep -E '^(GroupMembers|GroupMembership|NestedGroups): .'; }

clean() {
    trap - EXIT
    trap '' INT TERM HUP
    if exists; then
        if ! ours; then
            echo "$user is not this script's account, so it was left alone."
            exit 1
        fi
        echo "Deleting $user..."
        # First, so the list keeps no trace of a deleted account.
        dseditgroup -o edit -d "$user" -t user "$group"
        sysadminctl -deleteUser "$user" 2>&1 | grep -iE 'error|fail'
    fi
    if exists || [ -e "/Users/$user" ]; then
        echo "NOT FULLY DELETED. Remove \"$full\" in System Settings > Users & Groups."
        exit 1
    fi
    if [ -n "${before+set}" ] && [ "$(allowed)" != "$before" ]; then
        echo "The account is gone, but the Screen Sharing access list changed. It was:"
        echo "$before"
        echo "It is now:"
        allowed
        exit 1
    fi
    echo "Clean: no $user account, home folder or access entry is left."
    exit "${1:-0}"
}

if [ "$(id -u)" != 0 ]; then
    echo "Run this with sudo."
    exit 1
fi
if [ "${1:-}" = clean ]; then
    clean
fi
if exists || [ -e "/Users/$user" ]; then
    echo "$user already exists. If this script left it behind, run it again with: clean"
    exit 1
fi
# Without Full Disk Access macOS lets root create an account but not delete it.
if ! ls "/Users/${SUDO_USER:-}/Library/Safari" >/dev/null 2>&1; then
    echo "This session has no Full Disk Access, so the account could not be deleted again."
    echo "Nothing was created."
    exit 1
fi

before=$(allowed)
password=$(openssl rand -hex 8)
trap 'clean 1' EXIT
trap 'exit 130' INT TERM HUP

sysadminctl -addUser "$user" -fullName "$full" -password "$password" 2>&1 | grep -iE 'error|fail'
if ! ours; then
    echo "The Mac did not create the account."
    exit 1
fi
if dseditgroup -o checkmember -m "$user" admin >/dev/null 2>&1; then
    echo "The account became an administrator, which it must not be."
    exit 1
fi
if ! dseditgroup -o edit -a "$user" -t user "$group"; then
    echo "The account could not be allowed to use Screen Sharing."
    exit 1
fi

echo
echo "Temporary account ready. In another window, run the probe with:"
echo "  user      $user"
echo "  password  $password"
echo
echo "Press Return here when the probe has finished. The account is deleted then, or"
echo "after $((wait_seconds / 60)) minutes, or if this window closes."
read -r -t "$wait_seconds" _
clean
