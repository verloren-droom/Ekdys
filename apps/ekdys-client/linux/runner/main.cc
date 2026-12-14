#include "../../desktop/account_ffi.h"
#include "ekdys_application.h"

int main(int argc, char** argv) {
  ekdys::AccountInputProtected();
  g_autoptr(EkdysApplication) app = ekdys_application_new();
  return g_application_run(G_APPLICATION(app), argc, argv);
}
