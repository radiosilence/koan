-- Run with osascript against a main build with Accessibility permission.
-- Start with only the player open and Keep running in the menu bar enabled.
tell application "System Events"
    tell (first application process whose bundle identifier is "cc.blit.koan.desktop")
        if (count windows) is not 1 then error "Start with only the player open"
        if (count menu bars) < 2 then error "Enable Keep running in the menu bar"
        set frontmost to true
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
            if frontmost and (count windows) is 1 then
                if value of attribute "AXMain" of window 1 then return
            end if
            delay 0.1
        end repeat
        error "Open kōan did not restore one foreground player window"
    end tell
end tell
