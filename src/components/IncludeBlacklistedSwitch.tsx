import { FormControlLabel, Switch } from "@mui/material";
import { useUi } from "../app/store";

export function IncludeBlacklistedSwitch() {
  const include = useUi((state) => state.includeBlacklisted);
  const setInclude = useUi((state) => state.setIncludeBlacklisted);

  return (
    <FormControlLabel
      sx={{ ml: 0 }}
      label="Include blacklisted"
      control={<Switch size="small" checked={include} onChange={(_, checked) => setInclude(checked)} />}
    />
  );
}
