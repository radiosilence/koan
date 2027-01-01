-- Run with osascript against a main build with Accessibility permission.
-- Start with only the player open and Keep running in the menu bar enabled.
on playerFocused(playerPID)
    tell application "System Events"
        tell (first application process whose unix id is playerPID)
            if (count windows) is not 1 then return false
            if name of window 1 is not "kōan" then return false
            if (value of attribute "AXFocused" of window 1) is not true then return false
            return frontmost
        end tell
    end tell
end playerFocused

tell application "System Events"
    set playerPID to unix id of first application process whose bundle identifier is "cc.blit.koan.desktop"
    tell (first application process whose unix id is playerPID)
        if (count windows) is not 1 then error "Start with only the player open"
        if (count menu bars) < 2 then error "Enable Keep running in the menu bar"
        set frontmost to true
        repeat with attempt from 1 to 50
            if my playerFocused(playerPID) then exit repeat
            if attempt is 50 then error "Timed out waiting for the player. No shortcut sent."
            delay 0.1
        end repeat
        -- System Events sends keys to the foreground app. Check again at dispatch.
        if not my playerFocused(playerPID) then error "Player is not focused. No shortcut sent."
        keystroke "w" using command down
        repeat 50 times
            if (count windows) is 0 then exit repeat
            delay 0.1
        end repeat
        if (count windows) is not 0 then error "⌘W did not close the player"
        tell menu bar item 1 of last menu bar
            click
            click menu item "Open kōan" of menu 1
        end tell
        repeat 50 times
            if my playerFocused(playerPID) then return
            delay 0.1
        end repeat
        error "Open kōan did not restore one foreground player window"
    end tell
end tell
