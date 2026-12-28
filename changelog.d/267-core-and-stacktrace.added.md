- A crash report can carry a `stacktrace` next to its `coredump`: it is grouped
  by the stacktrace's frames, and both can be downloaded, the stacktrace from
  `/rest/v1/targets/{id}/crashes/{crashId}/stacktrace` (#267)
