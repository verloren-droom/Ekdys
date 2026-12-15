#pragma once

#include <flutter_linux/flutter_linux.h>

void register_file_drop(FlView* view);
void attach_file_drop(FlView* main, FlView* view);
