#ifndef EKDYS_APPLICATION_H_
#define EKDYS_APPLICATION_H_

#include <gtk/gtk.h>

G_DECLARE_FINAL_TYPE(EkdysApplication,
                     ekdys_application,
                     EKDYS,
                     APPLICATION,
                     GtkApplication)

/**
 * ekdys_application_new:
 *
 * Creates a new Flutter-based application.
 *
 * Returns: a new #EkdysApplication.
 */
EkdysApplication* ekdys_application_new();

#endif  // EKDYS_APPLICATION_H_
