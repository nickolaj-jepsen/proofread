# 1. The window is a sidebar, a list column and a main area

Status: accepted

The window has a title bar, a repository sidebar, one list column and the main area, plus a panel down the right side only while finishing a review; each region keeps one purpose in every state of the application, and there is no bottom panel. The sidebar navigates and filters the repository (clicking a branch reveals its tip in the whole graph the list column shows, and its eyes hide refs from that graph; it does not choose a scope), the list column lists what is being chosen from (commits, and in a review its files), and the main area shows the thing chosen. A review adds one header row between the title bar and the regions, which names it and carries its commands; it is not a region and holds nothing the regions show.
