#pragma once

// A null request reads the current user's XDG startup entry.
const char* launch_at_login(const char* config_home, const char* executable,
                            const bool* enabled);
