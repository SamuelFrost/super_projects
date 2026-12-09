// A browser with no saved Scaling Mode starts at None.
// The client reads this before it connects. A saved choice is left as it is.
if (localStorage.getItem("resize") === null) {
  localStorage.setItem("resize", "off");
}
