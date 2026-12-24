//! Original icon set. The shapes are in art.rs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Icon {
    Wifi, WifiOff, Bluetooth, Battery, BatteryCharging, Bell, BellOff, Sun, Volume, VolumeMute, Refresh,
    Power, Desktop, Settings, Search, Info, Trophy, Clock, Star, StarOutline, Play, Folder, Plus, Check,
    Close, ChevronLeft, ChevronRight, Dice, Camera, Chart, Gamepad, Handheld, Cartridge, Disc, Monitor,
    Chip, Bolt, Fan, Palette, Download, Edit, Trash, Lock, Warning, Memory, Layers,
}
